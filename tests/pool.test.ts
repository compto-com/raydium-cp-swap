import * as anchor from "@anchor-lang/core";
import { Program, BN, web3 } from "@anchor-lang/core";
import { RaydiumCpSwap } from "../target/types/raydium_cp_swap";
import { Keypair, PublicKey } from "@solana/web3.js";
import { getAccount, getAssociatedTokenAddressSync } from "@solana/spl-token";
import { assert } from "chai";
import {
  createTokenMintAndAssociatedTokenAccount,
  deposit,
  getOracleAccountAddress,
  getPoolAddress,
  initialize,
  sendTransaction,
  swap_base_input,
  swap_base_output,
} from "./utils";

// The program holds exactly one pool, so this suite is ordered: the pool is
// created once and every later case swaps against it.
describe("single fee-less pool", () => {
  anchor.setProvider(anchor.AnchorProvider.env());
  const connection = anchor.getProvider().connection;
  const owner = anchor.Wallet.local().payer; // the localnet admin
  const program = anchor.workspace.RaydiumCpSwap as Program<RaydiumCpSwap>;
  const [poolAddress] = getPoolAddress(program.programId);

  const initAmount0 = new BN(10_000_000_000);
  const initAmount1 = new BN(20_000_000_000);

  let token0: PublicKey;
  let token0Program: PublicKey;
  let token1: PublicKey;
  let token1Program: PublicKey;

  async function expectError(
    promise: Promise<unknown>,
    needle: string | RegExp
  ) {
    try {
      await promise;
    } catch (e: any) {
      const text = `${e}\n${(e.logs ?? []).join("\n")}`;
      if (typeof needle === "string") {
        assert.include(text, needle, `expected error containing "${needle}"`);
      } else {
        assert.match(text, needle);
      }
      return;
    }
    assert.fail(`expected the transaction to fail with "${needle}"`);
  }

  async function balance(address: PublicKey, tokenProgram: PublicKey) {
    return (await getAccount(connection, address, "processed", tokenProgram))
      .amount;
  }

  function userAta(mint: PublicKey, tokenProgram: PublicKey) {
    return getAssociatedTokenAddressSync(
      mint,
      owner.publicKey,
      false,
      tokenProgram
    );
  }

  async function snapshot() {
    const pool = await program.account.poolState.fetch(poolAddress);
    return {
      vault0: await balance(pool.token0Vault, token0Program),
      vault1: await balance(pool.token1Vault, token1Program),
      user0: await balance(userAta(token0, token0Program), token0Program),
      user1: await balance(userAta(token1, token1Program), token1Program),
    };
  }

  // Clock sysvar layout: slot, epoch_start_timestamp, epoch,
  // leader_schedule_epoch, unix_timestamp (i64 at offset 32).
  async function clockUnixTimestamp() {
    const info = await connection.getAccountInfo(
      web3.SYSVAR_CLOCK_PUBKEY,
      "processed"
    );
    return info!.data.readBigInt64LE(32);
  }

  before(async () => {
    // one legacy SPL mint and one plain Token-2022 mint
    [{ token0, token0Program }, { token1, token1Program }] =
      await createTokenMintAndAssociatedTokenAccount(
        connection,
        owner,
        new Keypair(),
        null
      );
  });

  it("rejects mints with a transfer fee", async () => {
    const [
      { token0: t0, token0Program: p0 },
      { token1: t1, token1Program: p1 },
    ] = await createTokenMintAndAssociatedTokenAccount(
      connection,
      owner,
      new Keypair(),
      // even a 0% transfer fee is rejected: its authority could raise it later
      { transferFeeBasisPoints: 0, MaxFee: 0 }
    );
    await expectError(
      initialize(program, owner, t0, p0, t1, p1, { initAmount0, initAmount1 }),
      "NotSupportMint"
    );
  });

  it("rejects initialize from a non-admin", async () => {
    const stranger = Keypair.generate();
    await sendTransaction(
      connection,
      [
        web3.SystemProgram.transfer({
          fromPubkey: owner.publicKey,
          toPubkey: stranger.publicKey,
          lamports: web3.LAMPORTS_PER_SOL,
        }),
      ],
      [owner]
    );

    await expectError(
      initialize(
        program,
        stranger,
        token0,
        token0Program,
        token1,
        token1Program,
        { initAmount0, initAmount1 },
        undefined,
        owner.publicKey
      ),
      "ConstraintAddress"
    );
  });

  it("admin creates the pool with permanent liquidity", async () => {
    const { poolState } = await initialize(
      program,
      owner,
      token0,
      token0Program,
      token1,
      token1Program,
      { initAmount0, initAmount1 }
    );

    assert(poolState.token0Mint.equals(token0));
    assert(poolState.token1Mint.equals(token1));
    assert(
      poolState.observationKey.equals(
        getOracleAccountAddress(poolAddress, program.programId)[0]
      )
    );

    const { vault0, vault1 } = await snapshot();
    assert.equal(vault0.toString(), initAmount0.toString());
    assert.equal(vault1.toString(), initAmount1.toString());
  });

  it("cannot create a second pool", async () => {
    const [
      { token0: t0, token0Program: p0 },
      { token1: t1, token1Program: p1 },
    ] = await createTokenMintAndAssociatedTokenAccount(
      connection,
      owner,
      new Keypair(),
      null
    );
    await expectError(
      initialize(program, owner, t0, p0, t1, p1, { initAmount0, initAmount1 }),
      "already in use"
    );
  });

  for (const zeroForOne of [true, false]) {
    it(`swap base input ${
      zeroForOne ? "0 -> 1" : "1 -> 0"
    } charges no pool fee`, async () => {
      const [inMint, inProgram, outMint, outProgram] = zeroForOne
        ? [token0, token0Program, token1, token1Program]
        : [token1, token1Program, token0, token0Program];
      const before = await snapshot();
      const [x, y] = zeroForOne
        ? [before.vault0, before.vault1]
        : [before.vault1, before.vault0];

      const amountIn = 100_000_000n;
      const out = (amountIn * y) / (x + amountIn); // pure x*y=k, no fee

      await swap_base_input(
        program,
        owner,
        inMint,
        inProgram,
        outMint,
        outProgram,
        new BN(amountIn.toString()),
        new BN(out.toString())
      );

      const after = await snapshot();
      const [xAfter, yAfter] = zeroForOne
        ? [after.vault0, after.vault1]
        : [after.vault1, after.vault0];
      const [userInDelta, userOutDelta] = zeroForOne
        ? [before.user0 - after.user0, after.user1 - before.user1]
        : [before.user1 - after.user1, after.user0 - before.user0];

      assert.equal(userInDelta, amountIn);
      assert.equal(userOutDelta, out);
      assert.equal(xAfter - x, amountIn, "the whole input lands in the vault");
      assert.equal(y - yAfter, out);
      assert(xAfter * yAfter >= x * y, "k must not decrease");
    });
  }

  for (const zeroForOne of [true, false]) {
    it(`swap base output ${
      zeroForOne ? "0 -> 1" : "1 -> 0"
    } charges no pool fee`, async () => {
      const [inMint, inProgram, outMint, outProgram] = zeroForOne
        ? [token0, token0Program, token1, token1Program]
        : [token1, token1Program, token0, token0Program];
      const before = await snapshot();
      const [x, y] = zeroForOne
        ? [before.vault0, before.vault1]
        : [before.vault1, before.vault0];

      const amountOut = 50_000_000n;
      await swap_base_output(
        program,
        owner,
        inMint,
        inProgram,
        outMint,
        outProgram,
        new BN(amountOut.toString()),
        new BN("100000000000")
      );

      const after = await snapshot();
      const [xAfter, yAfter] = zeroForOne
        ? [after.vault0, after.vault1]
        : [after.vault1, after.vault0];
      const [userPaid, userReceived] = zeroForOne
        ? [before.user0 - after.user0, after.user1 - before.user1]
        : [before.user1 - after.user1, after.user0 - before.user0];

      // pure x*y=k, rounded up in the pool's favor
      const numerator = x * amountOut;
      const denominator = y - amountOut;
      const expectedIn = (numerator + denominator - 1n) / denominator;
      assert.equal(userReceived, amountOut);
      assert.equal(userPaid, expectedIn);
      assert.equal(y - yAfter, amountOut);
      assert.equal(xAfter - x, expectedIn);
      assert(xAfter * yAfter >= x * y, "k must not decrease");
    });
  }

  const Q32 = 1n << 32n;
  const big = (n: BN) => BigInt(n.toString());

  async function fetchOracle() {
    const [address] = getOracleAccountAddress(poolAddress, program.programId);
    const o = await program.account.observationState.fetch(
      address,
      "processed"
    );
    const prices = (p: typeof o.cumulative) => [
      big(p.token0X32),
      big(p.token1X32),
    ];
    return {
      poolId: o.poolId,
      lastUpdate: big(o.lastUpdateTimestamp),
      lastPrices: prices(o.lastPrices),
      cumulative: prices(o.cumulative),
    };
  }

  const pricesOf = ({ vault0, vault1 }: { vault0: bigint; vault1: bigint }) => [
    (vault1 * Q32) / vault0,
    (vault0 * Q32) / vault1,
  ];

  it("records swaps in the oracle", async () => {
    const before = await fetchOracle();
    assert(before.poolId.equals(poolAddress));
    assert.deepEqual(before.lastPrices, pricesOf(await snapshot()));

    // wait for the cluster clock to move past the last update
    while ((await clockUnixTimestamp()) <= before.lastUpdate) {
      await new Promise((r) => setTimeout(r, 200));
    }
    await swap_base_input(
      program,
      owner,
      token0,
      token0Program,
      token1,
      token1Program,
      new BN(1_000_000),
      new BN(0)
    );
    const after = await fetchOracle();

    const elapsed = after.lastUpdate - before.lastUpdate;
    assert(elapsed > 0n, "lastUpdate must advance");
    assert.deepEqual(after.lastPrices, pricesOf(await snapshot()));
    // the elapsed time is charged at the price before this swap
    for (const i of [0, 1]) {
      assert.equal(
        after.cumulative[i] - before.cumulative[i],
        before.lastPrices[i] * elapsed
      );
    }
  });

  it("enforces slippage limits", async () => {
    await expectError(
      swap_base_input(
        program,
        owner,
        token0,
        token0Program,
        token1,
        token1Program,
        new BN(100_000_000),
        new BN("100000000000")
      ),
      "ExceededSlippage"
    );
    await expectError(
      swap_base_output(
        program,
        owner,
        token0,
        token0Program,
        token1,
        token1Program,
        new BN(50_000_000),
        new BN(1)
      ),
      "ExceededSlippage"
    );
  });

  it("rejects swapping a token for itself", async () => {
    await expectError(
      swap_base_input(
        program,
        owner,
        token0,
        token0Program,
        token0,
        token0Program,
        new BN(100_000_000),
        new BN(0)
      ),
      // Anchor's duplicate-mutable-account check usually fires before the
      // program's own InvalidVault check; either rejection is fine.
      /InvalidVault|ConstraintDuplicateMutableAccount/
    );
  });

  it("cannot drain the output vault", async () => {
    const { vault1 } = await snapshot();
    await expectError(
      swap_base_output(
        program,
        owner,
        token0,
        token0Program,
        token1,
        token1Program,
        new BN(vault1.toString()),
        new BN("18446744073709551615")
      ),
      "ZeroTradingTokens"
    );
  });

  // token0 plays the part of COMP; the localnet admin that of comptoken-program
  describe("deposits", () => {
    const plenty = new BN("1000000000000");

    const depositComp = (maxAmount: BN, depositor: Keypair = owner) =>
      deposit(
        program,
        depositor,
        token0,
        token0Program,
        token1,
        maxAmount,
        owner.publicKey
      );

    const buyComp = (usdcIn: number) =>
      swap_base_input(
        program,
        owner,
        token1,
        token1Program,
        token0,
        token0Program,
        new BN(usdcIn),
        new BN(0)
      );

    async function anchorPrice() {
      const pool = await program.account.poolState.fetch(
        poolAddress,
        "processed"
      );
      return big(pool.anchorToken0PriceX32);
    }

    /** The most COMP the vault can hold with its price at 98% of `anchor`. */
    const vaultAtFloor = (vault1: bigint, anchor: bigint) =>
      (vault1 * Q32 * 10_000n) / (anchor * 9_800n);

    /** Travels to `hour` o'clock UTC, `days` days from today. */
    async function timeTravel(days: number, hour: number) {
      const today = (await clockUnixTimestamp()) / 86_400n;
      const target = (today + BigInt(days)) * 86_400n + BigInt(hour * 3_600);
      const response = await fetch(connection.rpcEndpoint, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          jsonrpc: "2.0",
          id: 1,
          method: "surfnet_timeTravel",
          params: [{ absoluteTimestamp: Number(target) * 1000 }],
        }),
      });
      const { error } = (await response.json()) as any;
      assert.isUndefined(error, JSON.stringify(error));
      while ((await clockUnixTimestamp()) < target) {
        await new Promise((r) => setTimeout(r, 200));
      }
    }

    it("only the depositor can deposit", async () => {
      const stranger = Keypair.generate();
      await expectError(depositComp(plenty, stranger), "ConstraintAddress");
    });

    it("the first deposit of the day lowers the price to 98% of the TWAP", async () => {
      // a full lookback without trades, so that the TWAP is the spot price
      await timeTravel(2, 1);
      const before = await snapshot();
      await depositComp(plenty);
      const after = await snapshot();

      const anchor = await anchorPrice();
      assert.equal(anchor, pricesOf(before)[0]);
      assert.equal(after.vault0, vaultAtFloor(before.vault1, anchor));
      assert.equal(before.user0 - after.user0, after.vault0 - before.vault0);
      assert.equal(after.vault1, before.vault1);
      // the oracle sees the deposit right away
      assert.deepEqual((await fetchOracle()).lastPrices, pricesOf(after));
    });

    it("deposits nothing at the floor", async () => {
      const before = await snapshot();
      // not `plenty`, which would make this a duplicate transaction
      await depositComp(plenty.addn(1));
      assert.deepEqual(await snapshot(), before);
    });

    it("later deposits that day return the price to the same floor", async () => {
      const anchor = await anchorPrice();
      await buyComp(500_000_000);
      // the TWAP itself has moved away from the anchor by the end of the day
      await timeTravel(0, 23);

      const before = await snapshot();
      // limited by the reserves
      await depositComp(new BN(1_000));
      const partial = await snapshot();
      assert.equal(partial.vault0 - before.vault0, 1_000n);
      // limited by the floor
      await depositComp(plenty);
      const after = await snapshot();
      assert.equal(after.vault0, vaultAtFloor(before.vault1, anchor));
      assert.equal(await anchorPrice(), anchor, "the anchor must not move");
    });

    it("the next day's first deposit moves the anchor, even without reserves", async () => {
      const anchor = await anchorPrice();
      await timeTravel(2, 1);
      const before = await snapshot();
      await depositComp(new BN(0));
      assert.deepEqual(await snapshot(), before);
      assert.equal(await anchorPrice(), pricesOf(before)[0]);
      assert.notEqual(await anchorPrice(), anchor);
    });

    it("the day's first swap sets the anchor when it comes before any deposit", async () => {
      const anchor = await anchorPrice();
      await timeTravel(2, 1);
      const before = await snapshot();
      await buyComp(500_000_000);
      assert.equal(await anchorPrice(), pricesOf(before)[0]);
      assert.notEqual(await anchorPrice(), anchor);

      // and a later deposit that day uses that anchor
      const afterSwap = await snapshot();
      await depositComp(plenty);
      const after = await snapshot();
      assert.equal(
        after.vault0,
        vaultAtFloor(afterSwap.vault1, pricesOf(before)[0])
      );
    });
  });
});

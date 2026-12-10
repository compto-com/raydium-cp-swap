# raydium-cp-swap

Compto's stripped-down fork of Raydium's constant product AMM. Each deployment holds exactly one pool:

- **One pool**, created once by the admin at a fixed PDA (`[POOL_SEED]`)
- **Zero fees**: swaps follow pure `x * y = k`, with no trade, protocol, fund, creator or pool-creation fees
- **Permanent liquidity**: the liquidity supplied at `initialize` can never be withdrawn, and there are no LP tokens
- Token-2022 mints are supported, except mints with the transfer-fee extension, which `initialize` rejects so no swap ever pays a fee
- **24-hour TWAP oracle** made of fixed 10-minute windows.
- **Floor-limited deposits**: comptoken-program, and nobody else, can add liquidity to the pool, but only until the price is down to 98% of the day's anchored TWAP

Instructions: `initialize`, `swap_base_input`, `swap_base_output`, `deposit`.

This fork diverges heavily from the upstream program, so Raydium's audit and bug bounty do not cover it.

## Deposits

comptoken-program calls `deposit` by CPI, signing with its `global_data` PDA, for both the daily distribution and intra-day top-ups. It takes the reserves available as `max_amount`, deposits as much of that as fits above the floor price, and records the resulting price in the oracle.

The floor is 98% of the anchor price. The first `deposit` of each UTC day sets the anchor to the current TWAP, and it stays there for the rest of the day. So comptoken-program should:

- not call `deposit` until the day's distribution has run, or the anchor is set too early
- call it right after the distribution, or the anchor is set too late.

the anchor being early/late isn't a problem per se, but could lead to a different TWAP value anchored. the twap intentionally moves slowly though, so it is unlikely to matter in practice.

Tokens must not be transferred straight into a vault: the oracle would not see them until the next swap or deposit. This is not a
vulnerability, it just makes the twap less responsive.

## Environment Setup

1. Install `Rust`

   ```shell
   curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
   rustup default 1.91.0
   ```

2. Install `Solana `

   ```shell
   sh -c "$(curl -sSfL https://release.anza.xyz/v3.1.10/install)"
   ```

   then run `solana-keygen new` to create a keypair at the default location.

3. install `Anchor`

   ```shell
   # Installing using Anchor version manager (avm)
   cargo install --git https://github.com/solana-foundation/anchor avm --locked --force
   # Install anchor
   avm install 1.0.2
   avm use 1.0.2
   ```

## Quickstart

Clone the repository and test the program.

```shell

git clone https://github.com/compto-com/raydium-cp-swap
cd raydium-cp-swap && yarn && yarn test
```

## License

Raydium constant product swap is licensed under the Apache License, Version 2.0.

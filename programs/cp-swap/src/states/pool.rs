use crate::error::ErrorCode;
use crate::states::{ObservationState, Prices};
use anchor_lang::prelude::*;
/// Seed to derive account address and signature
#[constant]
pub const POOL_SEED: &[u8] = b"pool";
#[constant]
pub const POOL_VAULT_SEED: &[u8] = b"pool_vault";

/// Days start at midnight UTC, like comptoken-program's daily distributions.
pub const SECONDS_PER_DAY: u64 = 24 * 60 * 60;

pub const Q32: u128 = (u32::MAX as u128) + 1; // 2^32

/// The program's single pool. Fee-less, and its liquidity is permanent:
/// there are no LP tokens and no way to withdraw.
#[account]
#[derive(Default, Debug, InitSpace)]
pub struct PoolState {
    /// Token A
    pub token_0_vault: Pubkey,
    /// Token B
    pub token_1_vault: Pubkey,
    /// Mint information for token A
    pub token_0_mint: Pubkey,
    /// Mint information for token B
    pub token_1_mint: Pubkey,
    /// token_0 program
    pub token_0_program: Pubkey,
    /// token_1 program
    pub token_1_program: Pubkey,
    /// observation account to store oracle data
    pub observation_key: Pubkey,
    /// bump of the vault authority PDA
    pub auth_bump: u8,
    /// mint0 and mint1 decimals
    pub mint_0_decimals: u8,
    pub mint_1_decimals: u8,
    /// UTC day (days since the unix epoch) the anchor prices were set on
    pub anchor_day: u64,
    /// TWAP as of the first swap or deposit on `anchor_day`, Q32.32
    pub anchor_token_0_price_x32: u128,
    pub anchor_token_1_price_x32: u128,
}

impl PoolState {
    pub const LEN: usize = 8 + Self::INIT_SPACE;

    pub fn token_prices(vault_0: u128, vault_1: u128) -> Prices {
        Prices {
            token_0_x32: vault_1 * Q32 / vault_0,
            token_1_x32: vault_0 * Q32 / vault_1,
        }
    }

    /// Sets the day's anchor prices to the current TWAP, if this is the first swap or deposit
    /// since midnight UTC.
    pub fn refresh_anchor(&mut self, observation_state: &mut ObservationState, now: u64) {
        let today = now / SECONDS_PER_DAY;
        if self.anchor_day == today {
            return;
        }
        observation_state.advance(now);
        let twap = observation_state.twap();
        self.anchor_day = today;
        self.anchor_token_0_price_x32 = twap.token_0_x32;
        self.anchor_token_1_price_x32 = twap.token_1_x32;
    }

    /// Validates that `vault_a` and `vault_b` are this pool's two distinct vaults (in
    /// either order), and returns the prices at the given balances.
    pub fn prices(
        &self,
        vault_a_key: Pubkey,
        vault_b_key: Pubkey,
        vault_a_amount: u128,
        vault_b_amount: u128,
    ) -> Result<Prices> {
        if vault_a_key == self.token_0_vault && vault_b_key == self.token_1_vault {
            Ok(Self::token_prices(vault_a_amount, vault_b_amount))
        } else if vault_a_key == self.token_1_vault && vault_b_key == self.token_0_vault {
            Ok(Self::token_prices(vault_b_amount, vault_a_amount))
        } else {
            err!(ErrorCode::InvalidVault)
        }
    }
}

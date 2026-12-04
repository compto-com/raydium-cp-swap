use anchor_lang::prelude::*;

/// Emitted when swap
#[event]
pub struct SwapEvent {
    pub pool_id: Pubkey,
    pub input_vault_before: u64,
    pub output_vault_before: u64,
    pub input_amount: u64,
    pub output_amount: u64,
    pub base_input: bool,
    pub input_mint: Pubkey,
    pub output_mint: Pubkey,
}

/// Emitted when comptoken-program deposits, even if there was no room to deposit anything
#[event]
pub struct DepositEvent {
    pub pool_id: Pubkey,
    pub deposit_mint: Pubkey,
    pub deposit_vault_before: u64,
    pub other_vault_amount: u64,
    pub amount: u64,
    /// TWAP of the deposited token as of the day's first deposit, Q32.32
    pub anchor_price_x32: u128,
}

use crate::curve::calculator::CurveCalculator;
use crate::error::ErrorCode;
use crate::states::*;
use crate::utils::token::*;
use anchor_lang::prelude::*;
use anchor_spl::token_interface::{Mint, TokenAccount, TokenInterface};

#[derive(Accounts)]
pub struct Deposit<'info> {
    /// comptoken-program's authority, which owns the reserves being deposited
    #[account(address = crate::depositor::ID)]
    pub depositor: Signer<'info>,

    /// The program's single pool
    #[account(mut)]
    pub pool_state: Box<Account<'info, PoolState>>,

    /// The reserves to deposit from
    #[account(
        mut,
        token::authority = depositor.key(),
    )]
    pub depositor_token_account: Box<InterfaceAccount<'info, TokenAccount>>,

    /// The pool's vault for the deposited token. Validated against pool_state in the handler.
    #[account(
        mut,
        token::token_program = deposit_token_program,
    )]
    pub deposit_vault: Box<InterfaceAccount<'info, TokenAccount>>,

    /// The pool's vault for the other token. Validated against pool_state in the handler.
    pub other_vault: Box<InterfaceAccount<'info, TokenAccount>>,

    /// The mint of the deposited token
    #[account(address = deposit_vault.mint)]
    pub deposit_token_mint: Box<InterfaceAccount<'info, Mint>>,

    /// SPL program for the deposited token
    pub deposit_token_program: Interface<'info, TokenInterface>,

    /// The program account for the oracle
    #[account(mut, address = pool_state.observation_key)]
    pub observation_state: AccountLoader<'info, ObservationState>,
}

/// Deposits until the token's price is down to its floor (see `CurveCalculator::deposit_room`)
/// or `max_amount` is used up. Deposits nothing if the price is already at or below the floor.
pub fn deposit(ctx: Context<Deposit>, max_amount: u64) -> Result<()> {
    let now = block_timestamp()?;
    let today = now / SECONDS_PER_DAY;
    if ctx.accounts.pool_state.anchor_day != today {
        let twap = {
            let mut observation_state = ctx.accounts.observation_state.load_mut()?;
            observation_state.advance(now);
            observation_state.twap()
        };
        let pool_state = &mut ctx.accounts.pool_state;
        pool_state.anchor_day = today;
        pool_state.anchor_token_0_price_x32 = twap.token_0_x32;
        pool_state.anchor_token_1_price_x32 = twap.token_1_x32;
    }

    let pool_state = &ctx.accounts.pool_state;
    let deposit_vault_key = ctx.accounts.deposit_vault.key();
    let deposit_vault_amount = ctx.accounts.deposit_vault.amount;
    let other_vault_amount = ctx.accounts.other_vault.amount;

    let anchor_price_x32 = if deposit_vault_key == pool_state.token_0_vault {
        pool_state.anchor_token_0_price_x32
    } else {
        pool_state.anchor_token_1_price_x32
    };
    let amount =
        CurveCalculator::deposit_room(deposit_vault_amount, other_vault_amount, anchor_price_x32)
            .ok_or(ErrorCode::MathOverflow)?
            .min(max_amount);

    let new_prices = pool_state.prices(
        deposit_vault_key,
        ctx.accounts.other_vault.key(),
        u128::from(deposit_vault_amount) + u128::from(amount),
        u128::from(other_vault_amount),
    )?;
    ctx.accounts
        .observation_state
        .load_mut()?
        .update(now, new_prices);

    emit!(DepositEvent {
        pool_id: pool_state.key(),
        deposit_mint: ctx.accounts.deposit_token_mint.key(),
        deposit_vault_before: deposit_vault_amount,
        other_vault_amount,
        amount,
        anchor_price_x32,
    });

    transfer_from_user_to_pool_vault(
        ctx.accounts.depositor.to_account_info(),
        ctx.accounts.depositor_token_account.to_account_info(),
        ctx.accounts.deposit_vault.to_account_info(),
        ctx.accounts.deposit_token_mint.to_account_info(),
        ctx.accounts.deposit_token_program.to_account_info(),
        amount,
        ctx.accounts.deposit_token_mint.decimals,
    )
}

//! Swap calculations

use crate::curve::constant_product::ConstantProductCurve;
use crate::error::ErrorCode;
use crate::states::Q32;
use anchor_lang::prelude::*;

/// A deposit may lower the token's price to this share of its anchor TWAP, i.e. by 2%.
#[constant]
pub const DEPOSIT_FLOOR_BPS: u64 = 9_800;
const BPS_DENOMINATOR: u128 = 10_000;

/// Encodes all results of swapping from a source token to a destination token
#[derive(Debug, PartialEq)]
pub struct SwapResult {
    /// The new amount in the input token vault
    pub new_input_vault_amount: u128,
    /// The new amount in the output token vault
    pub new_output_vault_amount: u128,
    /// Amount the user pays in
    pub input_amount: u128,
    /// Amount the user receives
    pub output_amount: u128,
}

/// Constant product swap calculator. There are no fees.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CurveCalculator {}

impl CurveCalculator {
    pub fn validate_supply(token_0_amount: u64, token_1_amount: u64) -> Result<()> {
        if token_0_amount == 0 || token_1_amount == 0 {
            return Err(ErrorCode::EmptySupply.into());
        }
        Ok(())
    }

    /// Calculate how much destination token will be provided given an amount of source token.
    pub fn swap_base_input(
        input_amount: u128,
        input_vault_amount: u128,
        output_vault_amount: u128,
    ) -> Option<SwapResult> {
        let output_amount = ConstantProductCurve::swap_base_input(
            input_amount,
            input_vault_amount,
            output_vault_amount,
        );
        Some(SwapResult {
            new_input_vault_amount: input_vault_amount.checked_add(input_amount)?,
            new_output_vault_amount: output_vault_amount.checked_sub(output_amount)?,
            input_amount,
            output_amount,
        })
    }

    /// Calculate how much source token is required to receive an amount of destination token.
    pub fn swap_base_output(
        output_amount: u128,
        input_vault_amount: u128,
        output_vault_amount: u128,
    ) -> Option<SwapResult> {
        let input_amount = ConstantProductCurve::swap_base_output(
            output_amount,
            input_vault_amount,
            output_vault_amount,
        );
        Some(SwapResult {
            new_input_vault_amount: input_vault_amount.checked_add(input_amount)?,
            new_output_vault_amount: output_vault_amount.checked_sub(output_amount)?,
            input_amount,
            output_amount,
        })
    }

    /// How much of a token can be added to its vault, with nothing taken out of the other
    /// vault, before its price drops below `DEPOSIT_FLOOR_BPS` of `anchor_price_x32`.
    /// 0 if the price is already below that. None if the anchor price is 0.
    pub fn deposit_room(
        deposit_vault_amount: u64,
        other_vault_amount: u64,
        anchor_price_x32: u128,
    ) -> Option<u64> {
        // price = other / deposit >= anchor * floor  =>  deposit <= other / (anchor * floor)
        // prices are < 2^96, so neither side can overflow
        let max_vault_amount = (u128::from(other_vault_amount) * Q32 * BPS_DENOMINATOR)
            .checked_div(anchor_price_x32 * u128::from(DEPOSIT_FLOOR_BPS))?;
        let room = max_vault_amount.saturating_sub(deposit_vault_amount.into());
        Some(u64::try_from(room).unwrap_or(u64::MAX))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn deposit_room_lowers_price_by_two_percent() {
        // at the anchor of 2: 2_000_000 / (2 * 0.98) = 1_020_408.16
        let room = |deposit, other| CurveCalculator::deposit_room(deposit, other, 2 * Q32);
        assert_eq!(room(1_000_000, 2_000_000), Some(20_408));
        // nothing left once at the floor, or below it
        assert_eq!(room(1_020_408, 2_000_000), Some(0));
        assert_eq!(room(1_100_000, 2_000_000), Some(0));
        // a buy makes room again: 2_200_000 / 1.96 = 1_122_448.98
        assert_eq!(room(930_000, 2_200_000), Some(192_448));
    }

    #[test]
    fn deposit_room_rejects_a_zero_anchor() {
        assert_eq!(CurveCalculator::deposit_room(1, 1, 0), None);
    }

    proptest! {
        #[test]
        fn deposit_room_is_the_most_that_respects_the_floor(
            deposit_vault in 1..u64::MAX,
            other_vault in 1..u64::MAX,
            anchor in 1..(1u128 << 96),
        ) {
            let room = CurveCalculator::deposit_room(deposit_vault, other_vault, anchor).unwrap();
            // price >= floor, without dividing
            let above_floor = |deposit: u128| {
                (anchor * u128::from(DEPOSIT_FLOOR_BPS))
                    .checked_mul(deposit)
                    .is_some_and(|v| v <= u128::from(other_vault) * Q32 * BPS_DENOMINATOR)
            };
            let after = u128::from(deposit_vault) + u128::from(room);
            prop_assert!(room == 0 || above_floor(after));
            prop_assert!(room == u64::MAX || !above_floor(after + 1));
        }
    }

    #[test]
    fn swap_base_input_matches_curve() {
        let input_amount = 10_000u128;
        let input_vault_amount = 1_000_000u128;
        let output_vault_amount = 2_000_000u128;

        let result =
            CurveCalculator::swap_base_input(input_amount, input_vault_amount, output_vault_amount)
                .unwrap();
        let expected_output = ConstantProductCurve::swap_base_input(
            input_amount,
            input_vault_amount,
            output_vault_amount,
        );

        assert_eq!(result.input_amount, input_amount);
        assert_eq!(result.output_amount, expected_output);
        assert_eq!(
            result.new_input_vault_amount,
            input_vault_amount + input_amount
        );
        assert_eq!(
            result.new_output_vault_amount,
            output_vault_amount - expected_output
        );
    }

    #[test]
    fn swap_base_output_matches_curve() {
        let output_amount = 10_000u128;
        let input_vault_amount = 1_000_000u128;
        let output_vault_amount = 2_000_000u128;

        let result = CurveCalculator::swap_base_output(
            output_amount,
            input_vault_amount,
            output_vault_amount,
        )
        .unwrap();
        let expected_input = ConstantProductCurve::swap_base_output(
            output_amount,
            input_vault_amount,
            output_vault_amount,
        );

        assert_eq!(result.output_amount, output_amount);
        assert_eq!(result.input_amount, expected_input);
        assert_eq!(
            result.new_input_vault_amount,
            input_vault_amount + expected_input
        );
        assert_eq!(
            result.new_output_vault_amount,
            output_vault_amount - output_amount
        );
    }

    #[test]
    fn swap_base_input_zero_amount_is_noop() {
        let result = CurveCalculator::swap_base_input(0, 500_000, 750_000).unwrap();
        assert_eq!(result.input_amount, 0);
        assert_eq!(result.output_amount, 0);
        assert_eq!(result.new_input_vault_amount, 500_000);
        assert_eq!(result.new_output_vault_amount, 750_000);
    }
}

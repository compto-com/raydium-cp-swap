/// Oracle provides Time-Weighted Average Price (TWAP) for a pool
///
use anchor_lang::prelude::*;

/// Seed to derive account address and signature
#[constant]
pub const OBSERVATION_SEED: &[u8] = b"observation";

/// The TWAP only moves when one of these fixed, clock-aligned windows closes.
#[constant]
pub const TWAP_WINDOW_SECONDS: u64 = 10 * 60;
/// How far back the TWAP looks.
#[constant]
pub const TWAP_LOOKBACK_SECONDS: u64 = 24 * 60 * 60;

/// Number of windows in the lookback
pub const TWAP_WINDOWS: u64 = TWAP_LOOKBACK_SECONDS / TWAP_WINDOW_SECONDS;
/// N windows are delimited by N + 1 boundaries
pub const CHECKPOINT_NUM: usize = TWAP_WINDOWS as usize + 1;

/// Price of each token in terms of the other (raw units), Q32.32. Also used for
/// price * seconds accumulators, which are designed to wrap: only differences matter.
#[zero_copy(unsafe)]
#[repr(C, packed)]
#[derive(Default, Debug, PartialEq, Eq)]
pub struct Prices {
    pub token_0_x32: u128,
    pub token_1_x32: u128,
}

impl Prices {
    pub const LEN: usize = std::mem::size_of::<Prices>();

    /// The accumulator after this price has been in effect for `seconds`.
    fn accumulate(self, cumulative: Prices, seconds: u64) -> Prices {
        let add = |cumulative: u128, price: u128| {
            cumulative.wrapping_add(price.wrapping_mul(seconds.into()))
        };
        Prices {
            token_0_x32: add(cumulative.token_0_x32, self.token_0_x32),
            token_1_x32: add(cumulative.token_1_x32, self.token_1_x32),
        }
    }
}

#[account(zero_copy(unsafe))]
#[repr(C, packed)]
pub struct ObservationState {
    pub pool_id: Pubkey,
    /// when `last_prices` and `cumulative` were last updated
    pub last_update_timestamp: u64,
    /// the prices the last swap or deposit left the pool at
    pub last_prices: Prices,
    /// price * seconds accumulated up to `last_update_timestamp`
    pub cumulative: Prices,
    /// `cumulative` as of each window boundary. The boundary at unix time
    /// `n * TWAP_WINDOW_SECONDS` is stored at index `n % CHECKPOINT_NUM`.
    pub checkpoints: [Prices; CHECKPOINT_NUM],
}

impl ObservationState {
    pub const LEN: usize = std::mem::size_of::<ObservationState>() + 8; // discriminator

    /// Starts the oracle as if the pool had always traded at `prices`, so that there is a
    /// full lookback from the start. Expects a zeroed account.
    pub fn initialize(&mut self, pool_id: Pubkey, block_timestamp: u64, prices: Prices) {
        self.pool_id = pool_id;
        self.last_prices = prices;
        self.last_update_timestamp =
            (block_timestamp / TWAP_WINDOW_SECONDS - TWAP_WINDOWS) * TWAP_WINDOW_SECONDS;
        self.advance(block_timestamp);
    }

    /// Accounts for the time since the last update, closing any windows that ended in it.
    ///
    /// The elapsed time is charged at the price the last update left behind rather than at the
    /// current vault balances, so tokens sent straight to a vault can't rewrite past prices.
    pub fn advance(&mut self, block_timestamp: u64) {
        let last_update = self.last_update_timestamp;
        if block_timestamp <= last_update {
            return;
        }
        let prices = self.last_prices;
        let cumulative = self.cumulative;

        let current_window = block_timestamp / TWAP_WINDOW_SECONDS;
        // boundaries older than the lookback would only be overwritten again
        let first_window =
            (last_update / TWAP_WINDOW_SECONDS + 1).max(current_window - TWAP_WINDOWS);
        for window in first_window..=current_window {
            self.checkpoints[window as usize % CHECKPOINT_NUM] =
                prices.accumulate(cumulative, window * TWAP_WINDOW_SECONDS - last_update);
        }

        self.cumulative = prices.accumulate(cumulative, block_timestamp - last_update);
        self.last_update_timestamp = block_timestamp;
    }

    /// Records the prices that a swap or deposit leaves the pool at.
    pub fn update(&mut self, block_timestamp: u64, new_prices: Prices) {
        self.advance(block_timestamp);
        self.last_prices = new_prices;
    }

    /// Average prices over the last `TWAP_WINDOWS` closed windows, as of the last update.
    /// Call `advance` first to get the current value.
    pub fn twap(&self) -> Prices {
        let current_window = self.last_update_timestamp / TWAP_WINDOW_SECONDS;
        let checkpoint = |window: u64| self.checkpoints[window as usize % CHECKPOINT_NUM];
        let end = checkpoint(current_window);
        let start = checkpoint(current_window - TWAP_WINDOWS);
        let average =
            |end: u128, start: u128| end.wrapping_sub(start) / u128::from(TWAP_LOOKBACK_SECONDS);
        Prices {
            token_0_x32: average(end.token_0_x32, start.token_0_x32),
            token_1_x32: average(end.token_1_x32, start.token_1_x32),
        }
    }
}

/// Returns the current block timestamp
pub fn block_timestamp() -> Result<u64> {
    Ok(Clock::get()?.unix_timestamp as u64)
}

#[cfg(test)]
pub mod observation_test {
    use super::*;
    use crate::states::Q32;
    use proptest::prelude::*;

    const W: u64 = TWAP_WINDOW_SECONDS;
    const DAY: u64 = TWAP_LOOKBACK_SECONDS;
    /// a window boundary
    const START: u64 = 3_000_000 * W;

    fn prices(token_0: u128) -> Prices {
        Prices {
            token_0_x32: token_0 * Q32,
            token_1_x32: Q32 / token_0,
        }
    }

    fn oracle(block_timestamp: u64, initial: Prices) -> Box<ObservationState> {
        let mut state: Box<ObservationState> = Box::new(unsafe { std::mem::zeroed() });
        state.initialize(Pubkey::default(), block_timestamp, initial);
        state
    }

    fn twap_at(state: &mut ObservationState, block_timestamp: u64) -> Prices {
        state.advance(block_timestamp);
        state.twap()
    }

    #[test]
    fn observation_state_size_test() {
        assert_eq!(
            std::mem::size_of::<ObservationState>(),
            ObservationState::LEN - 8
        )
    }

    #[test]
    fn starts_at_the_initial_price() {
        for offset in [0, 1, W - 1] {
            let mut state = oracle(START + offset, prices(4));
            assert_eq!(state.twap(), prices(4));
            assert_eq!(twap_at(&mut state, START + 5 * W), prices(4));
        }
    }

    #[test]
    fn only_moves_when_a_window_closes() {
        let mut state = oracle(START, prices(1));
        state.update(START, prices(145));
        assert_eq!(twap_at(&mut state, START + W - 1), prices(1));
        // one of the 144 windows is now at 145
        let expected = 2 * Q32;
        let twap = twap_at(&mut state, START + W);
        assert_eq!({ twap.token_0_x32 }, expected);
        let twap = twap_at(&mut state, START + 2 * W - 1);
        assert_eq!({ twap.token_0_x32 }, expected);
    }

    #[test]
    fn weights_prices_by_time_within_a_window() {
        let mut state = oracle(START, prices(1));
        // at 289 for half of one window
        state.update(START + W / 4, prices(289));
        state.update(START + 3 * W / 4, prices(1));
        let twap = twap_at(&mut state, START + W);
        assert_eq!({ twap.token_0_x32 }, 2 * Q32);
    }

    #[test]
    fn forgets_prices_older_than_the_lookback() {
        let mut state = oracle(START, prices(1));
        state.update(START, prices(1_000));
        state.update(START + W, prices(1));
        let twap = twap_at(&mut state, START + DAY);
        assert!({ twap.token_0_x32 } > Q32);
        assert_eq!(twap_at(&mut state, START + DAY + W), prices(1));
    }

    #[test]
    fn quiet_periods_use_the_last_price() {
        for gap in [DAY, DAY + 1, DAY + W, 30 * DAY + 123] {
            let mut state = oracle(START, prices(1));
            state.update(START, prices(8));
            assert_eq!(twap_at(&mut state, START + gap), prices(8));
        }
    }

    #[test]
    fn round_trips_within_a_second_leave_no_trace() {
        let mut state = oracle(START, prices(2));
        state.update(START + 10, prices(1_000_000));
        state.update(START + 10, prices(2));
        assert_eq!(twap_at(&mut state, START + DAY), prices(2));
    }

    #[test]
    fn survives_accumulator_wrapping() {
        let mut state = oracle(START, prices(4));
        let near_max = Prices {
            token_0_x32: u128::MAX - Q32,
            token_1_x32: u128::MAX - Q32,
        };
        // shift every accumulator by the same amount, so that they wrap shortly
        let shift = |p: Prices| near_max.accumulate(p, 1);
        state.cumulative = shift(state.cumulative);
        for i in 0..CHECKPOINT_NUM {
            state.checkpoints[i] = shift(state.checkpoints[i]);
        }
        assert_eq!(twap_at(&mut state, START + 3 * W), prices(4));
    }

    proptest! {
        #[test]
        fn matches_a_second_by_second_average(
            offset in 0..W,
            trades in prop::collection::vec((0..4 * W, 1u128..1_000_000), 1..60),
            tail in 0..DAY + 2 * W,
        ) {
            let start = START + offset;
            let mut state = oracle(start, prices(7));
            let mut history = vec![(0, 7)];
            let mut now = start;
            for (delay, price) in trades {
                now += delay;
                state.update(now, prices(price));
                history.push((now, price));
            }
            now += tail;

            let end = now / W * W;
            let begin = end - DAY;
            let mut total = 0;
            for (i, &(from, price)) in history.iter().enumerate() {
                let to = history.get(i + 1).map_or(u64::MAX, |next| next.0);
                let seconds = to.min(end).saturating_sub(from.max(begin));
                total += price * Q32 * u128::from(seconds);
            }
            let twap = twap_at(&mut state, now);
            prop_assert_eq!({ twap.token_0_x32 }, total / u128::from(DAY));
        }
    }
}

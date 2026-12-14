//! Morpho contracts
//!
//! Types generated from ABI JSON files.
//!
//! [`Id`], [`Market`], and [`MarketParams`] types are created to avoid
//! the redundant definitions of such types.

#![allow(clippy::too_many_arguments)]

use alloy::{
    primitives::{Address, U256},
    sol,
};

/// Converts between two sol! structs with the same fields, through the Rust
/// tuple that sol! implements `From` both ways for.
macro_rules! convert_via_tuple {
    ($from:ty, $into:ty, $tuple:ty) => {
        impl From<$from> for $into {
            fn from(value: $from) -> $into {
                <$tuple>::from(value).into()
            }
        }

        impl From<$into> for $from {
            fn from(value: $into) -> $from {
                <$tuple>::from(value).into()
            }
        }
    };
}

type MarketTuple = (u128, u128, u128, u128, u128, u128);
type MarketParamsTuple = (Address, Address, Address, Address, U256);

sol! {
    type Id is bytes32;

    #[derive(Debug, Copy)]
    struct Market {
        uint128 totalSupplyAssets;
        uint128 totalSupplyShares;
        uint128 totalBorrowAssets;
        uint128 totalBorrowShares;
        uint128 lastUpdate;
        uint128 fee;
    }

    #[derive(Debug, Copy)]
    struct MarketParams {
        address loanToken;
        address collateralToken;
        address oracle;
        address irm;
        uint256 lltv;
    }
}

sol!(
    #[derive(Debug)]
    #[sol(rpc)]
    IMorpho,
    "abi/IMorpho.json"
);

convert_via_tuple!(IMorpho::Market, Market, MarketTuple);
convert_via_tuple!(IMorpho::MarketParams, MarketParams, MarketParamsTuple);

sol!(
    #[derive(Debug)]
    #[sol(rpc)]
    IMetaMorpho,
    "abi/IMetaMorphoV1_1.json"
);

convert_via_tuple!(IMetaMorpho::MarketParams, MarketParams, MarketParamsTuple);

sol!(
    #[derive(Debug)]
    #[sol(rpc)]
    IIrm,
    "abi/IIrm.json"
);

convert_via_tuple!(IIrm::Market, Market, MarketTuple);
convert_via_tuple!(IIrm::MarketParams, MarketParams, MarketParamsTuple);

sol!(
    #[derive(Debug)]
    #[sol(rpc)]
    MorphoEvents,
    "abi/MorphoEventsLib.json"
);

convert_via_tuple!(MorphoEvents::MarketParams, MarketParams, MarketParamsTuple);

sol!(
    #[derive(Debug)]
    #[sol(rpc)]
    MorphoIOracle,
    "abi/MorphoIOracle.json"
);

#[cfg(test)]
mod tests {
    use super::*;

    macro_rules! assert_same_market {
        ($a:expr, $b:expr) => {{
            let (a, b) = (&$a, &$b);
            assert_eq!(a.totalSupplyAssets, b.totalSupplyAssets);
            assert_eq!(a.totalSupplyShares, b.totalSupplyShares);
            assert_eq!(a.totalBorrowAssets, b.totalBorrowAssets);
            assert_eq!(a.totalBorrowShares, b.totalBorrowShares);
            assert_eq!(a.lastUpdate, b.lastUpdate);
            assert_eq!(a.fee, b.fee);
        }};
    }

    macro_rules! assert_same_params {
        ($a:expr, $b:expr) => {{
            let (a, b) = (&$a, &$b);
            assert_eq!(a.loanToken, b.loanToken);
            assert_eq!(a.collateralToken, b.collateralToken);
            assert_eq!(a.oracle, b.oracle);
            assert_eq!(a.irm, b.irm);
            assert_eq!(a.lltv, b.lltv);
        }};
    }

    // Every field holds a distinct value, so a positional mix-up cannot pass.
    fn market() -> Market {
        Market {
            totalSupplyAssets: 1,
            totalSupplyShares: 2,
            totalBorrowAssets: 3,
            totalBorrowShares: 4,
            lastUpdate: 5,
            fee: 6,
        }
    }

    fn params() -> MarketParams {
        MarketParams {
            loanToken: Address::with_last_byte(1),
            collateralToken: Address::with_last_byte(2),
            oracle: Address::with_last_byte(3),
            irm: Address::with_last_byte(4),
            lltv: U256::from(5),
        }
    }

    #[test]
    fn market_converts_field_by_field() {
        let imorpho = IMorpho::Market::from(market());
        assert_same_market!(imorpho, market());
        assert_same_market!(Market::from(imorpho), market());

        let irm = IIrm::Market::from(market());
        assert_same_market!(irm, market());
        assert_same_market!(Market::from(irm), market());
    }

    #[test]
    fn market_params_convert_field_by_field() {
        let imorpho = IMorpho::MarketParams::from(params());
        assert_same_params!(imorpho, params());
        assert_same_params!(MarketParams::from(imorpho), params());

        let meta = IMetaMorpho::MarketParams::from(params());
        assert_same_params!(meta, params());
        assert_same_params!(MarketParams::from(meta), params());

        let irm = IIrm::MarketParams::from(params());
        assert_same_params!(irm, params());
        assert_same_params!(MarketParams::from(irm), params());

        let events = MorphoEvents::MarketParams::from(params());
        assert_same_params!(events, params());
        assert_same_params!(MarketParams::from(events), params());
    }
}

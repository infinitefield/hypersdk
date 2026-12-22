# hypecli

A command-line interface for [Hyperliquid](https://app.hyperliquid.xyz), built on [hypersdk](https://github.com/infinitefield/hypersdk).

[![Crates.io](https://img.shields.io/crates/v/hypecli.svg)](https://crates.io/crates/hypecli)
[![License: MPL 2.0](https://img.shields.io/badge/License-MPL_2.0-blue.svg)](https://opensource.org/licenses/MPL-2.0)

## Installation

Quick install (prebuilt binary):

```bash
curl -fsSL https://raw.githubusercontent.com/infinitefield/hypersdk/main/hypecli/install.sh | sh
```

From crates.io:

```bash
cargo install hypecli
```

From source:

```bash
git clone https://github.com/infinitefield/hypersdk.git
cd hypersdk/hypecli
cargo install --path . --force
```

Run `hypecli --help` for command help or `hypecli --agent-help` for the full command reference.

## Signers & Keystores

Keystores live in `~/.foundry/keystores/` and are compatible with Foundry `cast`.

```bash
# Create and list keystores
hypecli account create --name my-wallet
hypecli account list

# Verify a Trezor address without sending a transaction
hypecli account test-signer --trezor-index 0
```

Signed commands accept:

- `--private-key 0x...`: direct hex private key
- `--keystore name`: Foundry keystore (repeat or comma-separate `--keystore k1,k2` for multiple local multisig signers)
- `--password pass`: keystore password (otherwise prompted; also `HYPECLI_PASSWORD`)
- `--trezor-index N` / `--trezor-path PATH`: select a Trezor derivation path directly
- No credential flag: scans connected Ledger and Trezor hardware wallets (Trezor checks saved paths in `~/.cache/hypecli/trezor-paths/`, then derives addresses locally from one xpub up to `--trezor-scan-limit`, default 10)
- `--chain mainnet|testnet`: target network (default `mainnet`)

## Presigning & Submitting Later

Every signed command (single-signer, multisig, and validator) supports `--presign <NONCE_OR_UTC_TIME>` to sign without submitting and print the `ActionRequest` JSON to stdout. Status logs go to stderr, so stdout pipes cleanly.

Accepted `--presign` values (naive timestamps are always UTC):

- Human UTC time: `"2026-12-01 20:30:30"`, `"2026-12-01 20:30:30.500"`, `"2026-12-01 20:30"`
- RFC3339: `"2026-12-01T20:30:30Z"`, `"2026-12-01T21:30:30+01:00"`
- Unix milliseconds: `1796157030000`

```bash
# Presign a single-signer transfer to a file
hypecli send \
  --keystore my-wallet \
  --token USDC \
  --amount 100 \
  --destination 0xRecipient... \
  --presign "2026-12-01 20:30:30" > send.json

# Presign a multisig action and print a ready-to-run curl command
hypecli validator delist \
  --coin APEX \
  --multi-sig-addr 0xValidatorMultiSig... \
  --keystore signer1,signer2 \
  --local \
  --presign "2026-12-01 20:30:30" \
  --curl

# Presign a multisig action with P2P or hardware co-signers (omit --local)
# Remote co-signers see the UTC nonce before approving in `hypecli multisig sign`
hypecli validator rotate-signer \
  --multi-sig-addr 0xValidatorMultiSig... \
  --keystore signer1 \
  --new-signer 0xNewHotSigner... \
  --presign "2026-12-01 20:30:30" > rotate.json
```

Submit a saved payload later with `hypecli submit` (validates signatures and chain before sending):

```bash
# Submit from a file
hypecli submit rotate.json

# Submit on testnet
hypecli submit --chain testnet rotate.json

# Pipe directly from presign into submit
hypecli validator delist --coin APEX --keystore my-wallet --presign 1796157030000 | hypecli submit

# Convert a saved JSON file into a curl command without submitting
hypecli submit rotate.json --curl
```

When using `curl` directly, Hyperliquid returns HTTP `200` for both accepted actions (`{"status":"ok",...}`) and rejections (`{"status":"err",...}`). Check `"status":"ok"` in the response body.

## Validators

Hyperliquid validators use two wallets:

- **Validator cold wallet**: owns staked HYPE, profile, commission, delegations, votes, and agent approvals. Supports `--multi-sig-addr` (local multi-keystore, hardware wallets, or P2P) and `--presign`.
- **Consensus hot signer**: single key configured in `node_config.json` for consensus and `jail` / `unjail`.

### Inspect Validators

```bash
# List all validators sorted by stake (add --active-only to filter)
hypecli validator list
hypecli validator list --active-only

# Inspect one validator by name or address (signer, multisig config, delegations, agents)
hypecli validator info infinitefield.xyz
hypecli validator info 0xValidatorAddress...
```

### Delist Votes (`validatorL1Vote`)

```bash
# Vote to delist a perp from a multisig validator wallet
hypecli validator delist \
  --coin APEX \
  --multi-sig-addr 0xValidatorMultiSig... \
  --keystore signer1,signer2 \
  --local

# Presign a delist vote for a future UTC time and print a curl command
hypecli validator delist \
  --coin APEX \
  --multi-sig-addr 0xValidatorMultiSig... \
  --keystore signer1,signer2 \
  --local \
  --presign "2026-12-22 09:30:00" \
  --curl
```

### Consensus Signer Rotation & Profile Changes

`rotate-signer` and `change-profile` preserve the validator's current `unjailed` status from `validatorSummaries` unless `--unjailed` or `--jail` is passed explicitly.

```bash
# Rotate the consensus hot signer
hypecli validator rotate-signer \
  --multi-sig-addr 0xValidatorMultiSig... \
  --keystore signer1 \
  --new-signer 0xNewConsensusSigner...

# Update profile fields (changing --ip automatically jails the validator on L1)
hypecli validator change-profile \
  --multi-sig-addr 0xValidatorMultiSig... \
  --keystore signer1 \
  --ip 203.0.113.10 \
  --name my-validator \
  --description "Validator node" \
  --commission-bps 100

# Register or unregister a validator
hypecli validator register \
  --multi-sig-addr 0xValidatorMultiSig... \
  --keystore signer1 \
  --ip 203.0.113.10 \
  --name my-validator \
  --description "Validator node" \
  --commission-bps 100 \
  --consensus-signer 0xConsensusSigner... \
  --initial-stake 10000

hypecli validator unregister --multi-sig-addr 0xValidatorMultiSig... --keystore signer1
```

### Staking & Delegations

Amounts are in HYPE (`1 HYPE = 10^8 wei`).

```bash
# Move HYPE between spot and staking (add --agent for agent-signed cDeposit2)
hypecli validator stake-deposit --multi-sig-addr 0xValidatorMultiSig... --keystore signer1 --amount 100
hypecli validator stake-withdraw --multi-sig-addr 0xValidatorMultiSig... --keystore signer1 --amount 100

# Delegate or undelegate staked HYPE
hypecli validator delegate --multi-sig-addr 0xValidatorMultiSig... --keystore signer1 --validator 0xValidator... --amount 100
hypecli validator undelegate --multi-sig-addr 0xValidatorMultiSig... --keystore signer1 --validator 0xValidator... --amount 100
```

### Agent Wallets, Risk-Free Rate Votes, and Jailing

```bash
# Approve or rotate a named agent wallet (e.g. publisher for validatorL1Stream)
hypecli validator approve-agent \
  --multi-sig-addr 0xValidatorMultiSig... \
  --keystore signer1 \
  --agent 0xPublisherAgent... \
  --name publisher

# Publish an aligned-quote-asset risk-free rate vote (0.04 = 4%)
hypecli validator vote-rate --private-key 0xAgentOrValidatorKey... --rate 0.04

# Jail or unjail using the consensus hot signer key
hypecli validator jail --private-key 0xConsensusSignerKey...
hypecli validator unjail --private-key 0xConsensusSignerKey...
```

## Multi-Sig (Local, Hardware & P2P)

Multi-sig actions coordinate over Iroh P2P gossip (mDNS, DNS, and relay fallback) with no central server, or locally with multiple keystores (`--keystore k1,k2 --local`) or hardware-wallet swapping.

### Setup & Configuration

```bash
# Convert a normal account to a 2-of-3 multisig
hypecli to-multisig \
  --keystore owner \
  --authorized-user 0xSigner1... \
  --authorized-user 0xSigner2... \
  --authorized-user 0xSigner3... \
  --threshold 2

# Update authorized signers or threshold
hypecli multisig update \
  --multi-sig-addr 0xMultiSig... \
  --keystore signer1 \
  --authorized-user 0xSigner1... \
  --authorized-user 0xSigner2... \
  --threshold 2

# Convert a multisig account back to a normal account
hypecli to-normal-user --multi-sig-addr 0xMultiSig... --keystore signer1
```

### Initiating & Co-Signing

Initiator starts a session and gets a connection ticket when local signers are below threshold:

```bash
hypecli send \
  --multi-sig-addr 0xMultiSig... \
  --keystore signer1 \
  --token USDC \
  --amount 100 \
  --destination 0xRecipient...
```

Co-signers inspect the action (and UTC nonce) and approve with `y`:

```bash
hypecli multisig sign \
  --multi-sig-addr 0xMultiSig... \
  --chain mainnet \
  --connect <ENDPOINT_TICKET> \
  --keystore signer2
```

Add `--local` to require all signatures locally without opening P2P gossip.

`--multi-sig-addr`, `--local`, `--presign`, and `--curl` work on:

- `send` (and legacy `multisig send-asset`)
- `order limit`, `order market`, `order cancel`
- `earn supply`, `earn withdraw`
- `vault deposit`, `vault withdraw`
- `outcome split`, `outcome merge`, `outcome merge-question`, `outcome negate`
- `dex halt`, `dex resume`, `dex sub-deployer`, `dex allow`, `dex disallow`, `dex reduce-only`, `dex cancel-all`
- `validator rotate-signer`, `change-profile`, `register`, `unregister`, `jail`, `unjail`, `stake-deposit`, `stake-withdraw`, `delegate`, `undelegate`, `approve-agent`, `vote-rate`, `delist`
- `prio bid`
- `to-normal-user` (and `multisig convert-to-normal-user`), `multisig update`, and (`--presign`/`--curl`) `to-multisig`

## Useful Commands

### Markets & Account Queries

```bash
# List perpetuals, spot markets, and HIP-3 DEXes
hypecli perps
hypecli perps --dex xyz
hypecli spot
hypecli dexes

# Query all balances (spot, perp, and all HIP-3 DEXes)
hypecli balance 0xAddress...
hypecli balance 0xAddress... --format table
hypecli balance 0xAddress... --format json --skip-hip3

# Query open positions, historical orders, and fills
hypecli positions 0xAddress... --format table
hypecli orders list 0xAddress... --coin BTC
hypecli orders fills 0xAddress... --format json
```

### Orders & Stealth TWAP

Asset names use `BTC` (perp), `PURR/USDC` (spot), or `xyz:BTC` (HIP-3 perp).

```bash
# Place a limit order (tif: gtc, alo, ioc)
hypecli order limit --keystore my-wallet --asset BTC --side buy --price 50000 --size 0.1 --tif gtc

# Place a market order with slippage cap
hypecli order market --keystore my-wallet --asset ETH --side sell --size 1 --slippage-price 3400

# Cancel by OID or CLOID
hypecli order cancel --keystore my-wallet --asset BTC --oid 123456789
hypecli order cancel --keystore my-wallet --asset BTC --cloid 0x0123456789abcdef0123456789abcdef

# Stealth TWAP: split 1 BTC across 10 randomized IOC slices over 5 minutes
hypecli twap --keystore my-wallet --asset BTC --side buy --size 1 --slices 10 --duration 300 --slippage-pct 0.5

# Quote-mode TWAP: chase top-of-book with ALO maker orders
hypecli twap --keystore my-wallet --asset ETH --side sell --size 10 --slices 5 --duration 600 --quote
```

### Transfers, Earn & Vaults

```bash
# Send to another user
hypecli send --keystore my-wallet --token USDC --amount 100 --destination 0xRecipient...

# Transfer between your own perp, spot, and HIP-3 DEX balances (omit --destination)
hypecli send --keystore my-wallet --token USDC --amount 100 --from perp --to spot
hypecli send --keystore my-wallet --token USDC --amount 100 --from perp --to xyz

# Hyperliquid Earn (omit --amount for max; token can be USDC, USDT0, or numeric index)
hypecli earn status --user 0xAddress... --token USDC
hypecli earn supply --keystore my-wallet --token USDC --amount 100
hypecli earn withdraw --keystore my-wallet --token USDC

# Vaults
hypecli vault details --vault 0xVault... --user 0xAddress...
hypecli vault deposit --keystore my-wallet --vault 0xVault... --amount 100
hypecli vault withdraw --keystore my-wallet --vault 0xVault... --amount 50
```

### HIP-4 Outcomes

```bash
hypecli outcome list --chain testnet
hypecli outcome split --chain testnet --keystore my-wallet --outcome 12 --amount 100
hypecli outcome merge --chain testnet --keystore my-wallet --outcome 12
hypecli outcome merge-question --chain testnet --keystore my-wallet --question 3
hypecli outcome negate --chain testnet --keystore my-wallet --question 3 --outcome 12 --amount 50
```

### HIP-3 DEX Deployers

```bash
# Inspect deployer config, sub-deployers, OI caps, and funding settings
hypecli dex info --dex xyz

# Halt or resume a coin
hypecli dex halt --keystore my-wallet --coin xyz:SP500
hypecli dex resume --keystore my-wallet --coin xyz:SP500

# Grant or revoke a sub-deployer permission (prefix HIP-3* permissions with hip3Star:)
hypecli dex sub-deployer --keystore my-wallet --dex xyz --user 0xSubDeployer... --permission setOracle
hypecli dex sub-deployer --keystore my-wallet --dex xyz --user 0xSubDeployer... --permission setOracle --revoke

# HIP-3* allowlist controls (testnet-only)
hypecli dex allow --chain testnet --keystore my-wallet --dex test --user 0xUser...
hypecli dex disallow --chain testnet --keystore my-wallet --dex test --user 0xUser...
hypecli dex reduce-only --chain testnet --keystore my-wallet --dex test --user 0xUser...
hypecli dex cancel-all --chain testnet --keystore my-wallet --dex test --user 0xUser...
hypecli dex star-state 0xUser... --chain testnet
```

### Gossip Priority Auction

5 Dutch auction slots (0-4) reset every ~3 minutes. Slot 0 is highest priority (~10 ms faster per slot level). Bids pay the live `currentGas` price at mining time; the difference up to `--max` is refunded.

```bash
hypecli prio status
hypecli prio bid --keystore my-wallet --ip 203.0.113.10 --max 1 --slot 0
```

### WebSocket Subscriptions

```bash
hypecli subscribe trades --asset BTC
hypecli subscribe bbo --asset PURR/USDC --format json
hypecli subscribe orderbook --asset ETH --depth 20
hypecli subscribe candles --asset xyz:BTC --interval 5m
hypecli subscribe all-mids --filter BTC,ETH
hypecli subscribe order-updates --user 0xAddress...
hypecli subscribe fills --user 0xAddress...
```

### Morpho Queries (HyperEVM)

```bash
hypecli morpho-position --address 0xAddress...
hypecli morpho-apy --market 0xMarketId...
hypecli morpho-vault-apy --vault 0xVaultAddress...
```

## Documentation & License

- [hypersdk Documentation](https://docs.rs/hypersdk)
- [Hyperliquid API Docs](https://hyperliquid.gitbook.io/hyperliquid-docs/)
- Licensed under [MPL-2.0](../LICENSE). Community-maintained; not officially affiliated with Hyperliquid.

# VAULT Contracts

Public Solana contract source for [VAULT](https://vault.claims).

The `vault-nft` program creates Metaplex Core NFTs with individual token vaults. Each vault follows its NFT: withdrawals are authorized by the current on-chain owner.

| | |
| --- | --- |
| Release | `v0.2.0` |
| Network | Solana mainnet-beta |
| Program | [`8cF3oa2vJt6xf65t1vGaDi7DUpA2QPALVLWaGFCMdDtN`](https://solscan.io/account/8cF3oa2vJt6xf65t1vGaDi7DUpA2QPALVLWaGFCMdDtN) |
| Framework | Anchor `0.31.1` · Metaplex Core `0.12.1` |

## How it works

- **1,000 NFTs.** Each serial is reserved once.
- **Two-step mint.** Payment burns 100,000 configured platform tokens and sends 0.45 SOL to the NFT pot plus 0.05 SOL to revenue. A separate transaction completes the NFT. Rent and transaction fees are additional.
- **Holder-controlled vaults.** Activation verifies five reward token accounts owned by the vault PDA. The current NFT owner can withdraw; transferring the NFT transfers vault control.
- **Fixed economics.** The administrator sets the platform mint and five reward mints once, before any paid mint. Collection royalties are 5%, split equally between the configured recipients.
- **Sales pause.** The administrator can pause new sales. After economics are configured, previously paid mints can still complete, and holders can activate or withdraw.

This repository contains the on-chain NFT program. Reward scheduling, trading, buybacks, and distribution services run separately and are outside this contract.

## Source

```text
programs/vault-nft/
├── src/lib.rs           # Instructions, accounts, validation, and tests
├── src/core_cpi.rs      # Metaplex Core instruction encoding
├── src/token_cpi.rs     # SPL Token / Token-2022 instruction encoding
├── src/loader_state.rs  # Upgradeable-loader state validation
├── Cargo.toml
├── Cargo.lock
├── Anchor.toml
├── rust-toolchain.toml
└── release.json         # Public addresses and release checksums
```

## Test and build

Install Rust with rustup, then run from the repository root:

```sh
python3 scripts/verify-release.py
cd programs/vault-nft
cargo fmt --check
cargo test --locked
```

The crate pins Rust `1.89.0`. Its native tests cover ownership checks, staged configuration, account layouts, and instruction encoding. CI runs these tests and checks the release source hashes.

From the repository root, build the Solana executable with the recorded SBF toolchain:

```sh
cargo +1.89.0 install cargo-build-sbf --version 4.2.0 --locked
cargo +1.89.0 build-sbf --manifest-path programs/vault-nft/Cargo.toml \
  --tools-version v1.56 --arch v3 -- --locked
```

The output is `programs/vault-nft/target/deploy/vault_nft.so`. Building and testing require no wallet credentials. Use the SBF command above for this release; full Anchor IDL generation is not part of the supported build path.

If you set `CARGO_HOME` or `RUSTUP_HOME`, use canonical paths without symlinks so compiler path remapping remains reproducible.

## Release verification

[release.json](programs/vault-nft/release.json) records the public program addresses, exact source hashes, build versions, and expected executable checksum. From the repository root, check a built or independently downloaded executable with:

```sh
python3 scripts/verify-release.py --binary programs/vault-nft/target/deploy/vault_nft.so
```

The expected release executable is **336,888 bytes**, with SHA-256:

```text
6ec1f50c6d47f3b5ffc9ed07e5d742eca4313390c5624586d41f714561bc2ab7
```

These checks establish consistency with the recorded release. They do not establish the current deployed bytes or replace an independent security audit. Upgrade authority, if retained, can replace program code. Public addresses are identifiers, not private keys.

## Contributing

Keep changes focused and include relevant tests. Run the checks above before opening a pull request. Contract changes require a deliberate update to the release manifest; do not update checksums merely to hide an unexpected mismatch.

Never commit wallet keypairs, seed phrases, `.env` files, private RPC URLs, or credentials. Local keys and build outputs are excluded by `.gitignore`.

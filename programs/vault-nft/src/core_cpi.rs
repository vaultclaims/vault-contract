//! Narrow encoders for VAULT's two immutable mpl-core@0.12.1 instruction recipes.
//! The pinned official builders are the byte/metas oracle in the tests below.
//! No account validation or Token-2022 decoding is implemented in this module.
//!
//! Wire layout is the generated SDK's Borsh format, not a new instruction ABI:
//! - Collection: 21 | name | URI | Some([Royalties(500, creators, None), None]) | None.
//! - Asset: 20 | AccountState | name | URI | None | None.
//! Strings and creator vectors use the official Anchor/Borsh serializers. Only
//! the fixed enum/option discriminants are emitted directly, avoiding linking
//! serializers and clone implementations for every unsupported Core plugin.
//! Collection authority remains a readonly non-signer; the same config PDA is
//! a readonly signer during asset creation. Optional account placeholders and
//! duplicate owner/payer metas match the SDK, including their order.
use anchor_lang::prelude::*;
use anchor_lang::solana_program::instruction::{AccountMeta, Instruction};

pub(crate) fn create_collection(
    collection: Pubkey,
    update_authority: Pubkey,
    payer: Pubkey,
    system_program: Pubkey,
    uri: &str,
    royalty_owners: [Pubkey; 2],
) -> Result<Instruction> {
    let mut data = Vec::with_capacity(100 + uri.len());
    data.push(21); // CreateCollectionV2 discriminator.
    "VAULT".serialize(&mut data)?;
    uri.serialize(&mut data)?;
    data.push(1); // Some(plugins).
    1u32.serialize(&mut data)?; // Exactly one plugin.
    data.push(0); // Plugin::Royalties (first Borsh enum variant).
    500u16.serialize(&mut data)?;
    super::royalty_creators(royalty_owners).serialize(&mut data)?;
    data.extend_from_slice(&[0, 0, 0]); // RuleSet::None, no plugin authority, no external adapters.
    Ok(Instruction {
        program_id: mpl_core::ID,
        accounts: vec![
            AccountMeta::new(collection, true),
            AccountMeta::new_readonly(update_authority, false),
            AccountMeta::new(payer, true),
            AccountMeta::new_readonly(system_program, false),
        ],
        data,
    })
}

pub(crate) fn create_asset(
    asset: Pubkey,
    collection: Pubkey,
    authority: Pubkey,
    owner_and_payer: Pubkey,
    system_program: Pubkey,
    name: &str,
    uri: &str,
) -> Result<Instruction> {
    let mut data = Vec::with_capacity(12 + name.len() + uri.len());
    data.extend_from_slice(&[20, 0]); // CreateV2, DataState::AccountState.
    name.serialize(&mut data)?;
    uri.serialize(&mut data)?;
    data.extend_from_slice(&[0, 0]); // No asset plugins or external adapters.
    Ok(Instruction {
        program_id: mpl_core::ID,
        accounts: vec![
            AccountMeta::new(asset, true),
            AccountMeta::new(collection, false),
            AccountMeta::new_readonly(authority, true),
            AccountMeta::new(owner_and_payer, true),
            AccountMeta::new_readonly(owner_and_payer, false),
            AccountMeta::new_readonly(mpl_core::ID, false), // Optional update authority omitted.
            AccountMeta::new_readonly(system_program, false),
            AccountMeta::new_readonly(mpl_core::ID, false), // Optional log wrapper omitted.
        ],
        data,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use mpl_core::{
        instructions::{CreateCollectionV2Builder, CreateV2Builder},
        types::{Creator, Plugin, PluginAuthorityPair, Royalties, RuleSet},
    };

    // The expected creator list is constructed independently of the production helper.
    #[test]
    fn collection_recipe_matches_pinned_sdk_bytes_and_metas() {
        let collection = Pubkey::new_unique();
        let authority = Pubkey::new_unique();
        let payer = Pubkey::new_unique();
        let system = anchor_lang::system_program::ID;
        let owner_a = Pubkey::new_unique();
        let owner_b = Pubkey::new_unique();
        let long_uri = format!("https://{}.json", "a".repeat(187));
        assert_eq!(long_uri.len(), 200);
        for uri in [
            "https://example.invalid/collection.json",
            "https://example.invalid/vault-鎖/🗝.json",
            &long_uri,
        ] {
            for owners in [[owner_a, owner_b], [owner_a, owner_a], [owner_b, owner_a]] {
                let creators = if owners[0] == owners[1] {
                    vec![Creator {
                        address: owners[0],
                        percentage: 100,
                    }]
                } else {
                    vec![
                        Creator {
                            address: owners[0],
                            percentage: 50,
                        },
                        Creator {
                            address: owners[1],
                            percentage: 50,
                        },
                    ]
                };
                let expected = CreateCollectionV2Builder::new()
                    .collection(collection)
                    .update_authority(Some(authority))
                    .payer(payer)
                    .system_program(system)
                    .name("VAULT".into())
                    .uri(uri.into())
                    .plugins(vec![PluginAuthorityPair {
                        plugin: Plugin::Royalties(Royalties {
                            basis_points: 500,
                            creators,
                            rule_set: RuleSet::None,
                        }),
                        authority: None,
                    }])
                    .instruction();
                assert_eq!(
                    create_collection(collection, authority, payer, system, uri, owners).unwrap(),
                    expected
                );
            }
        }
    }

    #[test]
    fn all_thousand_asset_recipes_match_pinned_sdk_bytes_and_metas() {
        let asset = Pubkey::new_unique();
        let collection = Pubkey::new_unique();
        let authority = Pubkey::new_unique();
        let owner = Pubkey::new_unique();
        let system = anchor_lang::system_program::ID;
        let long_base = format!("https://{}", "a".repeat(172));
        assert_eq!(long_base.len(), 180);
        for serial in 1..=1000 {
            for base in [
                "https://example.invalid/v1",
                "https://example.invalid/🔒///",
                &long_base,
            ] {
                let name = format!("VAULT #{serial:04}");
                let uri = format!("{}/{}.json", base.trim_end_matches('/'), serial);
                let expected = CreateV2Builder::new()
                    .asset(asset)
                    .collection(Some(collection))
                    .authority(Some(authority))
                    .payer(owner)
                    .owner(Some(owner))
                    .system_program(system)
                    .name(name.clone())
                    .uri(uri.clone())
                    .instruction();
                assert_eq!(
                    create_asset(asset, collection, authority, owner, system, &name, &uri).unwrap(),
                    expected
                );
            }
        }
    }
}

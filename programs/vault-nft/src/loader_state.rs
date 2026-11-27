//! Fixed loader-v3 header decoding, with anchor-lang@0.31.1 as the parity oracle.
//! Only the four Bincode loader-state variants are supported. Caller account,
//! executable, canonical address and upgrade-authority checks remain in Anchor.
use anchor_lang::solana_program::{
    bpf_loader_upgradeable::{self, UpgradeableLoaderState},
    program_error::ProgramError,
};
use anchor_lang::{error::ErrorCode, prelude::*};

fn invalid() -> anchor_lang::error::Error {
    ProgramError::InvalidAccountData.into()
}
fn bytes<const N: usize>(input: &[u8], offset: usize) -> Result<[u8; N]> {
    input
        .get(offset..offset + N)
        .ok_or_else(invalid)?
        .try_into()
        .map_err(|_| invalid())
}
fn optional_key(input: &[u8], offset: usize) -> Result<Option<Pubkey>> {
    match input.get(offset) {
        Some(0) => Ok(None),
        Some(1) => Ok(Some(Pubkey::new_from_array(bytes::<32>(
            input,
            offset + 1,
        )?))),
        _ => Err(invalid()),
    }
}
fn decode(input: &[u8]) -> Result<UpgradeableLoaderState> {
    match u32::from_le_bytes(bytes::<4>(input, 0)?) {
        0 => Ok(UpgradeableLoaderState::Uninitialized),
        1 => Ok(UpgradeableLoaderState::Buffer {
            authority_address: optional_key(input, 4)?,
        }),
        2 => Ok(UpgradeableLoaderState::Program {
            programdata_address: Pubkey::new_from_array(bytes::<32>(input, 4)?),
        }),
        3 => Ok(UpgradeableLoaderState::ProgramData {
            slot: u64::from_le_bytes(bytes::<8>(input, 4)?),
            upgrade_authority_address: optional_key(input, 12)?,
        }),
        _ => Err(invalid()),
    }
}

#[derive(Clone)]
pub struct ProgramData {
    pub slot: u64,
    pub upgrade_authority_address: Option<Pubkey>,
}
impl AccountDeserialize for ProgramData {
    fn try_deserialize(buf: &mut &[u8]) -> Result<Self> {
        Self::try_deserialize_unchecked(buf)
    }
    fn try_deserialize_unchecked(buf: &mut &[u8]) -> Result<Self> {
        match decode(buf)? {
            UpgradeableLoaderState::ProgramData {
                slot,
                upgrade_authority_address,
            } => Ok(Self {
                slot,
                upgrade_authority_address,
            }),
            _ => Err(ErrorCode::AccountNotProgramData.into()),
        }
    }
}
impl AccountSerialize for ProgramData {
    fn try_serialize<W: std::io::Write>(&self, _writer: &mut W) -> Result<()> {
        Ok(())
    }
}
impl Owner for ProgramData {
    fn owner() -> Pubkey {
        bpf_loader_upgradeable::ID
    }
}
#[cfg(feature = "idl-build")]
impl anchor_lang::IdlBuild for ProgramData {}
#[cfg(feature = "idl-build")]
impl anchor_lang::Discriminator for ProgramData {
    const DISCRIMINATOR: &'static [u8] = &[];
}

pub fn programdata_address(info: &AccountInfo) -> Result<Option<Pubkey>> {
    if *info.owner != bpf_loader_upgradeable::ID {
        return Ok(None);
    }
    match decode(&info.try_borrow_data()?)? {
        UpgradeableLoaderState::Program {
            programdata_address,
        } => Ok(Some(programdata_address)),
        // Match Anchor's unreachable branch for a genuine executable loader account.
        _ => unreachable!(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use anchor_lang::ProgramData as Official;
    use std::panic::{catch_unwind, AssertUnwindSafe};

    fn same(input: &[u8]) {
        let mut left = input;
        let mut right = input;
        assert_eq!(
            decode(input),
            UpgradeableLoaderState::try_deserialize_unchecked(&mut right),
            "loader bytes {input:?}"
        );
        let ours =
            ProgramData::try_deserialize(&mut left).map(|p| (p.slot, p.upgrade_authority_address));
        let expected =
            Official::try_deserialize(&mut right).map(|p| (p.slot, p.upgrade_authority_address));
        assert_eq!(ours, expected, "ProgramData bytes {input:?}");
        assert_eq!(left, input);
        assert_eq!(right, input);
    }
    fn headers() -> Vec<Vec<u8>> {
        let mut result = vec![0u32.to_le_bytes().to_vec()];
        for tag in [1u32, 3] {
            for option in 0..=255u8 {
                for slot in [0u64, 1, u64::MAX] {
                    let mut row = tag.to_le_bytes().to_vec();
                    if tag == 3 {
                        row.extend_from_slice(&slot.to_le_bytes());
                    }
                    row.push(option);
                    row.extend_from_slice(&[213; 32]);
                    result.push(row);
                }
            }
        }
        for key in [[0; 32], [213; 32], [255; 32]] {
            let mut row = 2u32.to_le_bytes().to_vec();
            row.extend_from_slice(&key);
            result.push(row);
        }
        for tag in [4u32, 255, 256, u32::MAX] {
            result.push(tag.to_le_bytes().to_vec());
        }
        result
    }
    fn representative_headers() -> Vec<Vec<u8>> {
        let mut values: Vec<_> = headers()
            .into_iter()
            .filter(|row| decode(row).is_ok())
            .collect();
        values.extend([
            vec![],
            vec![1, 0, 0],
            vec![1, 0, 0, 0, 255],
            vec![3, 0, 0, 0],
            vec![4, 0, 0, 0],
        ]);
        values
    }
    #[test]
    fn every_variant_option_byte_truncation_and_trailing_bytes_match_anchor() {
        for row in headers() {
            for len in 0..=row.len() {
                same(&row[..len]);
            }
            let mut trailing = row;
            trailing.extend_from_slice(&[0, 255, 89, 1, 0, 8]);
            same(&trailing);
        }
        let mut seed = 192837465u64;
        for len in 0..100 {
            for _ in 0..20 {
                let mut data = vec![];
                for _ in 0..len {
                    seed ^= seed << 13;
                    seed ^= seed >> 7;
                    seed ^= seed << 17;
                    data.push(seed as u8);
                }
                same(&data);
            }
        }
    }
    #[test]
    fn owner_noop_serialization_and_account_wrappers_match_anchor() {
        assert_eq!(ProgramData::owner(), Official::owner());
        let ours = ProgramData {
            slot: 1,
            upgrade_authority_address: Some(Pubkey::new_unique()),
        };
        let original = Official {
            slot: ours.slot,
            upgrade_authority_address: ours.upgrade_authority_address,
        };
        let mut a = vec![4, 5, 6];
        let mut b = a.clone();
        ours.try_serialize(&mut a).unwrap();
        original.try_serialize(&mut b).unwrap();
        assert_eq!(a, b);
        let key = Pubkey::new_unique();
        for owner in [
            bpf_loader_upgradeable::ID,
            anchor_lang::system_program::ID,
            Pubkey::new_unique(),
        ] {
            for lamports in [0, 1] {
                for mut data in representative_headers() {
                    let mut balance = lamports;
                    let info = AccountInfo::new(
                        &key,
                        false,
                        false,
                        &mut balance,
                        &mut data,
                        &owner,
                        false,
                        0,
                    );
                    let ours = Account::<ProgramData>::try_from(&info)
                        .map(|p| (p.slot, p.upgrade_authority_address));
                    let expected = Account::<Official>::try_from(&info)
                        .map(|p| (p.slot, p.upgrade_authority_address));
                    assert_eq!(ours, expected);
                }
            }
        }
    }
    #[test]
    fn program_address_reader_preserves_owner_borrow_and_unreachable_behavior() {
        let key = crate::ID;
        for owner in [
            bpf_loader_upgradeable::ID,
            anchor_lang::system_program::ID,
            Pubkey::new_unique(),
        ] {
            for mut data in representative_headers() {
                let mut balance = 1;
                let info =
                    AccountInfo::new(&key, false, false, &mut balance, &mut data, &owner, true, 0);
                let program = Program::<crate::program::VaultNft>::try_from(&info).unwrap();
                let ours = catch_unwind(AssertUnwindSafe(|| programdata_address(&info)));
                let expected = catch_unwind(AssertUnwindSafe(|| program.programdata_address()));
                assert_eq!(ours.is_ok(), expected.is_ok());
                if let (Ok(a), Ok(b)) = (ours, expected) {
                    assert_eq!(a, b);
                }
                let _held = info.try_borrow_mut_data().unwrap();
                assert_eq!(programdata_address(&info), program.programdata_address());
            }
        }
    }
}

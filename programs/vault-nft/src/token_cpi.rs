//! The two checked-token instructions VAULT uses, with the pinned SPL wire ABI.
//! Only instruction construction is narrower: the official Token/Token-2022
//! program allowlist, Anchor CPI accounts/seeds, account deserializers and all
//! mint/authority/extension validation remain unchanged.
use anchor_lang::{
    prelude::*,
    solana_program::{
        instruction::{AccountMeta, Instruction},
        program::invoke_signed,
        program_error::ProgramError,
    },
};
use anchor_spl::token_2022::spl_token_2022::check_spl_token_program_account;
use anchor_spl::token_interface::{BurnChecked, TransferChecked};

fn checked_data(discriminator: u8, amount: u64, decimals: u8) -> Vec<u8> {
    let mut data = Vec::with_capacity(10);
    data.push(discriminator);
    data.extend_from_slice(&amount.to_le_bytes());
    data.push(decimals);
    data
}

fn burn_instruction(
    program: Pubkey,
    source: Pubkey,
    mint: Pubkey,
    authority: Pubkey,
    amount: u64,
    decimals: u8,
) -> std::result::Result<Instruction, ProgramError> {
    check_spl_token_program_account(&program)?;
    Ok(Instruction {
        program_id: program,
        accounts: vec![
            AccountMeta::new(source, false),
            AccountMeta::new(mint, false),
            AccountMeta::new_readonly(authority, true),
        ],
        data: checked_data(15, amount, decimals),
    })
}

fn transfer_instruction(
    program: Pubkey,
    source: Pubkey,
    mint: Pubkey,
    destination: Pubkey,
    authority: Pubkey,
    amount: u64,
    decimals: u8,
) -> std::result::Result<Instruction, ProgramError> {
    check_spl_token_program_account(&program)?;
    Ok(Instruction {
        program_id: program,
        accounts: vec![
            AccountMeta::new(source, false),
            AccountMeta::new_readonly(mint, false),
            AccountMeta::new(destination, false),
            AccountMeta::new_readonly(authority, true),
        ],
        data: checked_data(12, amount, decimals),
    })
}

pub(crate) fn burn_checked<'info>(
    ctx: CpiContext<'_, '_, '_, 'info, BurnChecked<'info>>,
    amount: u64,
    decimals: u8,
) -> Result<()> {
    let instruction = burn_instruction(
        *ctx.program.key,
        *ctx.accounts.from.key,
        *ctx.accounts.mint.key,
        *ctx.accounts.authority.key,
        amount,
        decimals,
    )?;
    invoke_signed(
        &instruction,
        &[ctx.accounts.from, ctx.accounts.mint, ctx.accounts.authority],
        ctx.signer_seeds,
    )
    .map_err(Into::into)
}

pub(crate) fn transfer_checked<'info>(
    ctx: CpiContext<'_, '_, '_, 'info, TransferChecked<'info>>,
    amount: u64,
    decimals: u8,
) -> Result<()> {
    let instruction = transfer_instruction(
        *ctx.program.key,
        *ctx.accounts.from.key,
        *ctx.accounts.mint.key,
        *ctx.accounts.to.key,
        *ctx.accounts.authority.key,
        amount,
        decimals,
    )?;
    invoke_signed(
        &instruction,
        &[
            ctx.accounts.from,
            ctx.accounts.mint,
            ctx.accounts.to,
            ctx.accounts.authority,
        ],
        ctx.signer_seeds,
    )
    .map_err(Into::into)
}

#[cfg(test)]
mod tests {
    use super::*;
    use anchor_spl::{token::spl_token, token_2022::spl_token_2022};
    #[test]
    fn all_decimal_values_and_amount_boundaries_match_pinned_token_sdks() {
        let source = Pubkey::new_unique();
        let mint = Pubkey::new_unique();
        let destination = Pubkey::new_unique();
        let authority = Pubkey::new_unique();
        for program in [spl_token::ID, spl_token_2022::ID] {
            for amount in [
                0,
                1,
                255,
                256,
                65_535,
                65_536,
                u32::MAX as u64,
                u32::MAX as u64 + 1,
                100_000_000_000_000,
                u64::MAX,
            ] {
                for decimals in 0..=u8::MAX {
                    let burn = burn_instruction(program, source, mint, authority, amount, decimals)
                        .unwrap();
                    let transfer = transfer_instruction(
                        program,
                        source,
                        mint,
                        destination,
                        authority,
                        amount,
                        decimals,
                    )
                    .unwrap();
                    assert_eq!(
                        burn,
                        spl_token_2022::instruction::burn_checked(
                            &program,
                            &source,
                            &mint,
                            &authority,
                            &[],
                            amount,
                            decimals
                        )
                        .unwrap()
                    );
                    assert_eq!(
                        transfer,
                        spl_token_2022::instruction::transfer_checked(
                            &program,
                            &source,
                            &mint,
                            &destination,
                            &authority,
                            &[],
                            amount,
                            decimals
                        )
                        .unwrap()
                    );
                    if program == spl_token::ID {
                        assert_eq!(
                            burn,
                            spl_token::instruction::burn_checked(
                                &program,
                                &source,
                                &mint,
                                &authority,
                                &[],
                                amount,
                                decimals
                            )
                            .unwrap()
                        );
                        assert_eq!(
                            transfer,
                            spl_token::instruction::transfer_checked(
                                &program,
                                &source,
                                &mint,
                                &destination,
                                &authority,
                                &[],
                                amount,
                                decimals
                            )
                            .unwrap()
                        );
                    }
                }
            }
        }
    }
    #[test]
    fn unknown_program_rejection_matches_the_official_builder() {
        let wrong = Pubkey::new_unique();
        let account = Pubkey::new_unique();
        assert_eq!(
            burn_instruction(wrong, account, account, account, 1, 8),
            spl_token_2022::instruction::burn_checked(
                &wrong,
                &account,
                &account,
                &account,
                &[],
                1,
                8
            )
        );
        assert_eq!(
            transfer_instruction(wrong, account, account, account, account, 1, 8),
            spl_token_2022::instruction::transfer_checked(
                &wrong,
                &account,
                &account,
                &account,
                &account,
                &[],
                1,
                8
            )
        );
    }
}

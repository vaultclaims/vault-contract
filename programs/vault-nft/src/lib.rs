use anchor_lang::prelude::*;
use anchor_lang::system_program::{self, Transfer};
use anchor_spl::token_interface::{
    BurnChecked, Mint, TokenAccount, TokenInterface, TransferChecked,
};
use mpl_core::{
    accounts::BaseAssetV1,
    types::{Creator, Key as CoreKey, UpdateAuthority},
};

mod core_cpi;
mod loader_state;
use loader_state::ProgramData;
mod token_cpi;

declare_id!("8cF3oa2vJt6xf65t1vGaDi7DUpA2QPALVLWaGFCMdDtN");
const SUPPLY: u16 = 1000;
const POT_LAMPORTS: u64 = 450_000_000;
const REVENUE_LAMPORTS: u64 = 50_000_000;
const TOKEN_BURN: u64 = 100_000;

#[program]
pub mod vault_nft {
    use super::*;
    /// The deployment upgrade authority initializes the collection once. Core stores
    /// a PDA update authority, so no wallet can mint outside the paid-mint program.
    pub fn initialize(ctx: Context<Initialize>, args: InitializeArgs) -> Result<()> {
        require!(
            args.pot_wallet != Pubkey::default()
                && args.revenue_wallet != Pubkey::default()
                && args.pot_wallet != args.revenue_wallet
                && args
                    .royalty_owners
                    .iter()
                    .all(|owner| *owner != Pubkey::default()),
            VaultError::InvalidDestination
        );
        require!(
            args.metadata_base_uri.starts_with("https://") && args.metadata_base_uri.len() <= 180,
            VaultError::InvalidMetadata
        );
        require!(
            args.collection_uri.starts_with("https://") && args.collection_uri.len() <= 200,
            VaultError::InvalidMetadata
        );
        let config = &mut ctx.accounts.config;
        config.admin = ctx.accounts.admin.key();
        config.collection = ctx.accounts.collection.key();
        // The collection can exist before the platform token. Economic fields
        // are sealed once, by the administrator, before any paid NFT mint.
        config.platform_mint = Pubkey::default();
        config.pot_wallet = args.pot_wallet;
        config.revenue_wallet = args.revenue_wallet;
        config.reward_mints = [Pubkey::default(); 5];
        config.reward_token_programs = [Pubkey::default(); 5];
        config.metadata_base_uri = args.metadata_base_uri;
        config.minted = 0;
        config.reserved = 0;
        config.paused = true;
        config.bump = ctx.bumps.config;
        let config_info = config.to_account_info();
        let collection = ctx.accounts.collection.to_account_info();
        let payer = ctx.accounts.admin.to_account_info();
        let system = ctx.accounts.system_program.to_account_info();
        let core = ctx.accounts.core_program.to_account_info();
        let instruction = core_cpi::create_collection(
            collection.key(),
            config_info.key(),
            payer.key(),
            system.key(),
            &args.collection_uri,
            args.royalty_owners,
        )?;
        anchor_lang::solana_program::program::invoke(
            &instruction,
            &[core, collection, config_info, payer, system],
        )?;
        Ok(())
    }
    /// Bind the launched platform mint and reward rotation exactly once. This
    /// does not open sales: the administrator must unpause separately.
    pub fn configure_economics(
        ctx: Context<ConfigureEconomics>,
        args: ConfigureEconomicsArgs,
    ) -> Result<()> {
        configure_economics_state(
            &mut ctx.accounts.config,
            ctx.accounts.platform_mint.key(),
            *ctx.accounts.platform_mint.to_account_info().owner,
            ctx.accounts.platform_mint.decimals,
            args,
        )
    }
    pub fn set_paused(ctx: Context<Admin>, paused: bool) -> Result<()> {
        if !paused {
            require_economics(&ctx.accounts.config)?;
        }
        ctx.accounts.config.paused = paused;
        Ok(())
    }
    /// First phase: reserve a unique serial, burn exactly the platform token cost,
    /// and route the SOL payment. The receipt remains durable if create is delayed.
    pub fn pay_mint(ctx: Context<PayMint>, serial: u16, asset: Pubkey) -> Result<()> {
        require_economics(&ctx.accounts.config)?;
        require!(!ctx.accounts.config.paused, VaultError::Paused);
        require!((1..=SUPPLY).contains(&serial), VaultError::InvalidSerial);
        require!(ctx.accounts.config.reserved < SUPPLY, VaultError::SoldOut);
        let amount = platform_burn_amount(ctx.accounts.platform_mint.decimals)?;
        token_cpi::burn_checked(
            CpiContext::new(
                ctx.accounts.token_program.to_account_info(),
                BurnChecked {
                    mint: ctx.accounts.platform_mint.to_account_info(),
                    from: ctx.accounts.platform_tokens.to_account_info(),
                    authority: ctx.accounts.owner.to_account_info(),
                },
            ),
            amount,
            ctx.accounts.platform_mint.decimals,
        )?;
        system_program::transfer(
            CpiContext::new(
                ctx.accounts.system_program.to_account_info(),
                Transfer {
                    from: ctx.accounts.owner.to_account_info(),
                    to: ctx.accounts.pot_wallet.to_account_info(),
                },
            ),
            POT_LAMPORTS,
        )?;
        system_program::transfer(
            CpiContext::new(
                ctx.accounts.system_program.to_account_info(),
                Transfer {
                    from: ctx.accounts.owner.to_account_info(),
                    to: ctx.accounts.revenue_wallet.to_account_info(),
                },
            ),
            REVENUE_LAMPORTS,
        )?;
        let vault = &mut ctx.accounts.vault;
        vault.asset = asset;
        vault.serial = serial;
        vault.active = false;
        vault.minted = false;
        vault.bump = ctx.bumps.vault;
        vault.payer = ctx.accounts.owner.key();
        ctx.accounts.number.asset = asset;
        ctx.accounts.config.reserved = ctx
            .accounts
            .config
            .reserved
            .checked_add(1)
            .ok_or(VaultError::Arithmetic)?;
        emit!(MintPaid {
            asset,
            owner: vault.payer,
            serial
        });
        Ok(())
    }
    /// Second phase is permitted while mint sales are paused: already paid users can finish.
    pub fn complete_mint(ctx: Context<CompleteMint>) -> Result<()> {
        require_economics(&ctx.accounts.config)?;
        require!(!ctx.accounts.vault.minted, VaultError::AlreadyMinted);
        let config_info = ctx.accounts.config.to_account_info();
        let collection = ctx.accounts.collection.to_account_info();
        let asset = ctx.accounts.asset.to_account_info();
        let owner = ctx.accounts.owner.to_account_info();
        let system = ctx.accounts.system_program.to_account_info();
        let core = ctx.accounts.core_program.to_account_info();
        let bump = [ctx.accounts.config.bump];
        let seeds: &[&[u8]] = &[b"config", &bump];
        let instruction = core_cpi::create_asset(
            asset.key(),
            collection.key(),
            config_info.key(),
            owner.key(),
            system.key(),
            &format!("VAULT #{:04}", ctx.accounts.vault.serial),
            &format!(
                "{}/{}.json",
                ctx.accounts.config.metadata_base_uri.trim_end_matches('/'),
                ctx.accounts.vault.serial
            ),
        )?;
        anchor_lang::solana_program::program::invoke_signed(
            &instruction,
            &[
                core,
                asset,
                collection,
                config_info,
                owner.clone(),
                owner,
                system,
            ],
            &[seeds],
        )?;
        ctx.accounts.vault.minted = true;
        ctx.accounts.config.minted = ctx
            .accounts
            .config
            .minted
            .checked_add(1)
            .ok_or(VaultError::Arithmetic)?;
        emit!(VaultMinted {
            asset: ctx.accounts.asset.key(),
            serial: ctx.accounts.vault.serial
        });
        Ok(())
    }
    /// All reward ATAs must exist before eligibility. They are created by normal
    /// Associated Token instructions before this instruction in the same transaction.
    pub fn activate(ctx: Context<OwnerAction>) -> Result<()> {
        verify_owner(
            &ctx.accounts.asset,
            &ctx.accounts.owner,
            &ctx.accounts.config,
            &ctx.accounts.vault,
        )?;
        require!(
            ctx.remaining_accounts.len() == 5,
            VaultError::MissingTokenAccounts
        );
        for (index, account) in ctx.remaining_accounts.iter().enumerate() {
            let mint = ctx.accounts.config.reward_mints[index];
            let token_program = ctx.accounts.config.reward_token_programs[index];
            let expected =
                anchor_spl::associated_token::get_associated_token_address_with_program_id(
                    &ctx.accounts.vault.key(),
                    &mint,
                    &token_program,
                );
            require_keys_eq!(account.key(), expected, VaultError::InvalidTokenAccount);
            require_keys_eq!(
                *account.owner,
                token_program,
                VaultError::InvalidTokenProgram
            );
            let data = account.try_borrow_data()?;
            let token = TokenAccount::try_deserialize(&mut &data[..])?;
            require_keys_eq!(
                token.owner,
                ctx.accounts.vault.key(),
                VaultError::InvalidTokenAccount
            );
            require_keys_eq!(token.mint, mint, VaultError::InvalidMint);
        }
        ctx.accounts.vault.active = true;
        emit!(VaultActivated {
            asset: ctx.accounts.vault.asset
        });
        Ok(())
    }
    pub fn withdraw(ctx: Context<Withdraw>, amount: u64) -> Result<()> {
        verify_owner(
            &ctx.accounts.asset,
            &ctx.accounts.owner,
            &ctx.accounts.config,
            &ctx.accounts.vault,
        )?;
        require!(amount > 0, VaultError::InvalidAmount);
        require!(
            ctx.accounts
                .config
                .reward_mints
                .iter()
                .zip(ctx.accounts.config.reward_token_programs.iter())
                .any(|(mint, program)| *mint == ctx.accounts.mint.key()
                    && *program == ctx.accounts.token_program.key()),
            VaultError::InvalidMint
        );
        let asset = ctx.accounts.vault.asset;
        let bump = [ctx.accounts.vault.bump];
        let seeds: &[&[u8]] = &[b"vault", asset.as_ref(), &bump];
        token_cpi::transfer_checked(
            CpiContext::new_with_signer(
                ctx.accounts.token_program.to_account_info(),
                TransferChecked {
                    from: ctx.accounts.source.to_account_info(),
                    to: ctx.accounts.destination.to_account_info(),
                    mint: ctx.accounts.mint.to_account_info(),
                    authority: ctx.accounts.vault.to_account_info(),
                },
                &[seeds],
            ),
            amount,
            ctx.accounts.mint.decimals,
        )?;
        emit!(VaultWithdrawal {
            asset,
            owner: ctx.accounts.owner.key(),
            mint: ctx.accounts.mint.key(),
            amount
        });
        Ok(())
    }
}
fn valid_token_program(key: &Pubkey) -> bool {
    *key == anchor_spl::token::ID || *key == anchor_spl::token_2022::ID
}
fn require_economics(config: &Config) -> Result<()> {
    require!(
        config.platform_mint != Pubkey::default(),
        VaultError::EconomicsNotConfigured
    );
    Ok(())
}
fn platform_burn_amount(decimals: u8) -> Result<u64> {
    TOKEN_BURN
        .checked_mul(
            10u64
                .checked_pow(decimals as u32)
                .ok_or(VaultError::Arithmetic)?,
        )
        .ok_or(VaultError::Arithmetic.into())
}
fn configure_economics_state(
    config: &mut Config,
    platform_mint: Pubkey,
    platform_token_program: Pubkey,
    platform_decimals: u8,
    args: ConfigureEconomicsArgs,
) -> Result<()> {
    require!(
        config.platform_mint == Pubkey::default(),
        VaultError::EconomicsAlreadyConfigured
    );
    require!(
        config.paused
            && config.minted == 0
            && config.reserved == 0
            && config.reward_mints == [Pubkey::default(); 5]
            && config.reward_token_programs == [Pubkey::default(); 5],
        VaultError::InvalidConfigurationState
    );
    require!(
        platform_mint != Pubkey::default()
            && args
                .reward_mints
                .iter()
                .all(|mint| *mint != Pubkey::default()),
        VaultError::InvalidMint
    );
    for i in 0..5 {
        for j in i + 1..5 {
            require!(
                args.reward_mints[i] != args.reward_mints[j],
                VaultError::InvalidMint
            );
        }
    }
    require!(
        valid_token_program(&platform_token_program)
            && args.reward_token_programs.iter().all(valid_token_program),
        VaultError::InvalidTokenProgram
    );
    let platform_index = args
        .reward_mints
        .iter()
        .position(|mint| *mint == platform_mint)
        .ok_or(VaultError::InvalidMint)?;
    require_keys_eq!(
        args.reward_token_programs[platform_index],
        platform_token_program,
        VaultError::InvalidTokenProgram
    );
    // Reject an unusable platform mint before its identity becomes permanent.
    platform_burn_amount(platform_decimals)?;
    config.platform_mint = platform_mint;
    config.reward_mints = args.reward_mints;
    config.reward_token_programs = args.reward_token_programs;
    Ok(())
}
fn royalty_creators(owners: [Pubkey; 2]) -> Vec<Creator> {
    if owners[0] == owners[1] {
        vec![Creator {
            address: owners[0],
            percentage: 100,
        }]
    } else {
        owners
            .iter()
            .map(|owner| Creator {
                address: *owner,
                percentage: 50,
            })
            .collect()
    }
}
fn verify_owner(
    asset: &UncheckedAccount,
    owner: &Signer,
    config: &Account<Config>,
    vault: &Account<Vault>,
) -> Result<()> {
    require_economics(config)?;
    require!(vault.minted, VaultError::NotMinted);
    require_keys_eq!(asset.key(), vault.asset, VaultError::InvalidAsset);
    require_keys_eq!(*asset.owner, mpl_core::ID, VaultError::InvalidAsset);
    let data = asset.try_borrow_data()?;
    let core = BaseAssetV1::from_bytes(&data).map_err(|_| VaultError::InvalidAsset)?;
    validate_core_owner(&core, &owner.key(), &config.collection)
}
fn validate_core_owner(core: &BaseAssetV1, owner: &Pubkey, collection: &Pubkey) -> Result<()> {
    require!(core.key == CoreKey::AssetV1, VaultError::InvalidAsset);
    require_keys_eq!(core.owner, *owner, VaultError::OwnerRequired);
    require!(
        core.update_authority == UpdateAuthority::Collection(*collection),
        VaultError::InvalidCollection
    );
    Ok(())
}
#[derive(AnchorSerialize, AnchorDeserialize, Clone)]
pub struct InitializeArgs {
    pub collection_uri: String,
    pub metadata_base_uri: String,
    pub pot_wallet: Pubkey,
    pub revenue_wallet: Pubkey,
    pub royalty_owners: [Pubkey; 2],
}
#[derive(AnchorSerialize, AnchorDeserialize, Clone)]
pub struct ConfigureEconomicsArgs {
    pub reward_mints: [Pubkey; 5],
    pub reward_token_programs: [Pubkey; 5],
}
#[account]
pub struct Config {
    pub admin: Pubkey,
    pub collection: Pubkey,
    pub platform_mint: Pubkey,
    pub pot_wallet: Pubkey,
    pub revenue_wallet: Pubkey,
    pub reward_mints: [Pubkey; 5],
    pub reward_token_programs: [Pubkey; 5],
    pub minted: u16,
    pub reserved: u16,
    pub paused: bool,
    pub bump: u8,
    pub metadata_base_uri: String,
}
impl Config {
    pub const SPACE: usize = 8 + 32 * 15 + 2 + 2 + 1 + 1 + 4 + 180;
}
#[account]
pub struct Vault {
    pub asset: Pubkey,
    pub serial: u16,
    pub active: bool,
    pub minted: bool,
    pub bump: u8,
    pub payer: Pubkey,
}
impl Vault {
    pub const SPACE: usize = 8 + 32 + 2 + 1 + 1 + 1 + 32;
}
#[account]
pub struct NumberMarker {
    pub asset: Pubkey,
}
#[derive(Accounts)]
pub struct Initialize<'info> {
    #[account(mut)]
    pub admin: Signer<'info>,
    #[account(init,payer=admin,space=Config::SPACE,seeds=[b"config"],bump)]
    pub config: Account<'info, Config>,
    #[account(mut)]
    pub collection: Signer<'info>,
    pub program: Program<'info, crate::program::VaultNft>,
    #[account(constraint=loader_state::programdata_address(&program.to_account_info())?==Some(program_data.key()),constraint=program_data.upgrade_authority_address==Some(admin.key()) @ VaultError::AdminRequired)]
    pub program_data: Account<'info, ProgramData>,
    /// CHECK: fixed canonical Core program.
    #[account(address=mpl_core::ID)]
    pub core_program: UncheckedAccount<'info>,
    pub system_program: Program<'info, System>,
}
#[derive(Accounts)]
pub struct Admin<'info> {
    pub admin: Signer<'info>,
    #[account(mut,seeds=[b"config"],bump=config.bump,has_one=admin)]
    pub config: Account<'info, Config>,
}
#[derive(Accounts)]
pub struct ConfigureEconomics<'info> {
    pub admin: Signer<'info>,
    #[account(mut,seeds=[b"config"],bump=config.bump,has_one=admin)]
    pub config: Account<'info, Config>,
    pub platform_mint: InterfaceAccount<'info, Mint>,
}
#[derive(Accounts)]
#[instruction(serial:u16,asset:Pubkey)]
pub struct PayMint<'info> {
    #[account(mut)]
    pub owner: Signer<'info>,
    #[account(mut,seeds=[b"config"],bump=config.bump)]
    pub config: Account<'info, Config>,
    #[account(init,payer=owner,space=Vault::SPACE,seeds=[b"vault",asset.as_ref()],bump)]
    pub vault: Account<'info, Vault>,
    #[account(init,payer=owner,space=40,seeds=[b"number",config.key().as_ref(),&serial.to_le_bytes()],bump)]
    pub number: Account<'info, NumberMarker>,
    #[account(mut,address=config.platform_mint,mint::token_program=token_program)]
    pub platform_mint: InterfaceAccount<'info, Mint>,
    #[account(mut,token::mint=platform_mint,token::authority=owner,token::token_program=token_program)]
    pub platform_tokens: InterfaceAccount<'info, TokenAccount>,
    /// CHECK: immutable payment destination set at initialization.
    #[account(mut,address=config.pot_wallet)]
    pub pot_wallet: UncheckedAccount<'info>,
    /// CHECK: immutable payment destination set at initialization.
    #[account(mut,address=config.revenue_wallet)]
    pub revenue_wallet: UncheckedAccount<'info>,
    pub token_program: Interface<'info, TokenInterface>,
    pub system_program: Program<'info, System>,
}
#[derive(Accounts)]
pub struct CompleteMint<'info> {
    #[account(mut)]
    pub owner: Signer<'info>,
    #[account(mut,seeds=[b"config"],bump=config.bump)]
    pub config: Account<'info, Config>,
    #[account(mut,seeds=[b"vault",asset.key().as_ref()],bump=vault.bump,constraint=vault.payer==owner.key() @ VaultError::OwnerRequired,constraint=vault.asset==asset.key())]
    pub vault: Account<'info, Vault>,
    #[account(mut)]
    pub asset: Signer<'info>,
    /// CHECK: fixed collection created by initialize; CPI enforces Core ownership/authority.
    #[account(mut,address=config.collection)]
    pub collection: UncheckedAccount<'info>,
    /// CHECK: fixed canonical Core program.
    #[account(address=mpl_core::ID)]
    pub core_program: UncheckedAccount<'info>,
    pub system_program: Program<'info, System>,
}
#[derive(Accounts)]
pub struct OwnerAction<'info> {
    pub owner: Signer<'info>,
    #[account(seeds=[b"config"],bump=config.bump)]
    pub config: Account<'info, Config>,
    #[account(mut,seeds=[b"vault",asset.key().as_ref()],bump=vault.bump)]
    pub vault: Account<'info, Vault>,
    /// CHECK: owner/program/membership parsed in verify_owner every operation.
    pub asset: UncheckedAccount<'info>,
}
#[derive(Accounts)]
pub struct Withdraw<'info> {
    pub owner: Signer<'info>,
    #[account(seeds=[b"config"],bump=config.bump)]
    pub config: Account<'info, Config>,
    #[account(seeds=[b"vault",asset.key().as_ref()],bump=vault.bump)]
    pub vault: Account<'info, Vault>,
    /// CHECK: owner/program/membership parsed in verify_owner every operation.
    pub asset: UncheckedAccount<'info>,
    #[account(mint::token_program=token_program)]
    pub mint: InterfaceAccount<'info, Mint>,
    #[account(mut,token::mint=mint,token::authority=vault,token::token_program=token_program)]
    pub source: InterfaceAccount<'info, TokenAccount>,
    #[account(mut,token::mint=mint,token::authority=owner,token::token_program=token_program)]
    pub destination: InterfaceAccount<'info, TokenAccount>,
    pub token_program: Interface<'info, TokenInterface>,
}
#[event]
pub struct MintPaid {
    pub asset: Pubkey,
    pub owner: Pubkey,
    pub serial: u16,
}
#[event]
pub struct VaultMinted {
    pub asset: Pubkey,
    pub serial: u16,
}
#[event]
pub struct VaultActivated {
    pub asset: Pubkey,
}
#[event]
pub struct VaultWithdrawal {
    pub asset: Pubkey,
    pub owner: Pubkey,
    pub mint: Pubkey,
    pub amount: u64,
}
#[error_code]
pub enum VaultError {
    #[msg("Minting is paused")]
    Paused,
    #[msg("Collection is sold out")]
    SoldOut,
    #[msg("Invalid vault serial")]
    InvalidSerial,
    #[msg("Invalid metadata URL")]
    InvalidMetadata,
    #[msg("Wrong token mint")]
    InvalidMint,
    #[msg("Wrong token program")]
    InvalidTokenProgram,
    #[msg("Arithmetic overflow")]
    Arithmetic,
    #[msg("Already minted")]
    AlreadyMinted,
    #[msg("Mint is not completed")]
    NotMinted,
    #[msg("Current NFT owner must sign")]
    OwnerRequired,
    #[msg("Invalid Core NFT")]
    InvalidAsset,
    #[msg("Wrong NFT collection")]
    InvalidCollection,
    #[msg("All five reward token accounts are required")]
    MissingTokenAccounts,
    #[msg("Invalid reward token account")]
    InvalidTokenAccount,
    #[msg("Invalid amount")]
    InvalidAmount,
    #[msg("Deployment upgrade authority required")]
    AdminRequired,
    #[msg("Nonzero destinations and distinct pot/revenue wallets are required")]
    InvalidDestination,
    #[msg("Platform token and reward rotation are not configured")]
    EconomicsNotConfigured,
    #[msg("Platform token and reward rotation are already configured")]
    EconomicsAlreadyConfigured,
    #[msg("Economics require a paused, unused collection")]
    InvalidConfigurationState,
}

#[cfg(test)]
mod tests {
    use super::*;
    fn unconfigured_collection() -> Config {
        Config {
            admin: Pubkey::new_unique(),
            collection: Pubkey::new_unique(),
            platform_mint: Pubkey::default(),
            pot_wallet: Pubkey::new_unique(),
            revenue_wallet: Pubkey::new_unique(),
            reward_mints: [Pubkey::default(); 5],
            reward_token_programs: [Pubkey::default(); 5],
            minted: 0,
            reserved: 0,
            paused: true,
            bump: 254,
            metadata_base_uri: "https://vault.claims/metadata/v1".into(),
        }
    }
    fn economics(platform_program: Pubkey) -> (Pubkey, ConfigureEconomicsArgs) {
        let mints = std::array::from_fn(|_| Pubkey::new_unique());
        let mut programs = [anchor_spl::token::ID; 5];
        programs[2] = platform_program;
        (
            mints[2],
            ConfigureEconomicsArgs {
                reward_mints: mints,
                reward_token_programs: programs,
            },
        )
    }
    fn config_bytes(config: &Config) -> Vec<u8> {
        let mut bytes = Vec::new();
        config.try_serialize(&mut bytes).unwrap();
        bytes
    }
    #[test]
    fn collection_can_wait_for_economics_and_configuration_does_not_open_sales() {
        for program in [anchor_spl::token::ID, anchor_spl::token_2022::ID] {
            let mut config = unconfigured_collection();
            assert!(require_economics(&config).is_err());
            let identity = (
                config.admin,
                config.collection,
                config.pot_wallet,
                config.revenue_wallet,
                config.metadata_base_uri.clone(),
                config.bump,
            );
            let (mint, args) = economics(program);
            configure_economics_state(&mut config, mint, program, 6, args.clone()).unwrap();
            assert!(require_economics(&config).is_ok());
            assert!(config.paused);
            assert_eq!(config.platform_mint, mint);
            assert_eq!(config.reward_mints, args.reward_mints);
            assert_eq!(config.reward_token_programs, args.reward_token_programs);
            assert_eq!(
                (
                    config.admin,
                    config.collection,
                    config.pot_wallet,
                    config.revenue_wallet,
                    config.metadata_base_uri.clone(),
                    config.bump
                ),
                identity
            );
            assert_eq!((config.minted, config.reserved), (0, 0));
            let sealed = config_bytes(&config);
            // Even replaying the same configuration cannot reopen the binding.
            assert!(configure_economics_state(&mut config, mint, program, 6, args).is_err());
            assert_eq!(config_bytes(&config), sealed);
        }
    }
    #[test]
    fn economics_cannot_be_attached_to_live_used_or_partially_configured_state() {
        let changes: [fn(&mut Config); 5] = [
            |config| config.paused = false,
            |config| config.minted = 1,
            |config| config.reserved = 1,
            |config| config.reward_mints[0] = Pubkey::new_unique(),
            |config| config.reward_token_programs[0] = anchor_spl::token::ID,
        ];
        for change in changes {
            let mut config = unconfigured_collection();
            change(&mut config);
            let before = config_bytes(&config);
            let (mint, args) = economics(anchor_spl::token::ID);
            assert!(
                configure_economics_state(&mut config, mint, anchor_spl::token::ID, 6, args)
                    .is_err()
            );
            assert_eq!(config_bytes(&config), before);
        }
    }
    #[test]
    fn invalid_economics_fail_before_the_collection_binding_changes() {
        let program = anchor_spl::token::ID;
        let (mint, args) = economics(program);
        let mut rejected = vec![
            (Pubkey::default(), program, 6, args.clone()),
            (Pubkey::new_unique(), program, 6, args.clone()),
            (mint, system_program::ID, 6, args.clone()),
            (mint, anchor_spl::token_2022::ID, 6, args.clone()),
            (mint, program, 15, args.clone()),
            (mint, program, 255, args.clone()),
        ];
        for i in 0..5 {
            let mut empty = args.clone();
            empty.reward_mints[i] = Pubkey::default();
            rejected.push((mint, program, 6, empty));
            let mut foreign_program = args.clone();
            foreign_program.reward_token_programs[i] = system_program::ID;
            rejected.push((mint, program, 6, foreign_program));
            for j in i + 1..5 {
                let mut duplicate = args.clone();
                duplicate.reward_mints[j] = duplicate.reward_mints[i];
                rejected.push((mint, program, 6, duplicate));
            }
        }
        for (platform, owner, decimals, invalid) in rejected {
            let mut config = unconfigured_collection();
            let before = config_bytes(&config);
            assert!(
                configure_economics_state(&mut config, platform, owner, decimals, invalid).is_err()
            );
            assert_eq!(config_bytes(&config), before);
        }
    }
    #[test]
    fn fixed_burn_amount_accepts_the_u64_boundary_without_rounding() {
        assert_eq!(platform_burn_amount(0).unwrap(), 100_000);
        assert_eq!(platform_burn_amount(6).unwrap(), 100_000_000_000);
        assert_eq!(
            platform_burn_amount(14).unwrap(),
            10_000_000_000_000_000_000
        );
        assert!(platform_burn_amount(15).is_err());
        assert!(platform_burn_amount(255).is_err());
    }
    #[test]
    fn staged_configuration_preserves_existing_config_binary_offsets() {
        let config = unconfigured_collection();
        let bytes = config_bytes(&config);
        assert_eq!(Config::SPACE, 678);
        assert_eq!(&bytes[8..40], config.admin.as_ref());
        assert_eq!(&bytes[40..72], config.collection.as_ref());
        assert_eq!(&bytes[72..104], &[0; 32]);
        assert_eq!(&bytes[104..136], config.pot_wallet.as_ref());
        assert_eq!(&bytes[136..168], config.revenue_wallet.as_ref());
        assert!(bytes[168..488].iter().all(|byte| *byte == 0));
        assert_eq!(&bytes[488..494], &[0, 0, 0, 0, 1, 254]);
        assert_eq!(
            u32::from_le_bytes(bytes[494..498].try_into().unwrap()) as usize,
            config.metadata_base_uri.len()
        );
        assert_eq!(&bytes[498..], config.metadata_base_uri.as_bytes());
    }
    #[test]
    fn royalties_pay_owners_equally_and_combine_duplicate_owner() {
        let first = Pubkey::new_unique();
        let second = Pubkey::new_unique();
        let split = royalty_creators([first, second]);
        assert_eq!(split.len(), 2);
        assert_eq!(split[0].address, first);
        assert_eq!(split[1].address, second);
        assert_eq!(split[0].percentage, 50);
        assert_eq!(split[1].percentage, 50);
        let combined = royalty_creators([first, first]);
        assert_eq!(combined.len(), 1);
        assert_eq!(combined[0].address, first);
        assert_eq!(combined[0].percentage, 100);
    }
    fn asset(owner: Pubkey, collection: Pubkey) -> BaseAssetV1 {
        BaseAssetV1 {
            key: CoreKey::AssetV1,
            owner,
            update_authority: UpdateAuthority::Collection(collection),
            name: "VAULT #0001".into(),
            uri: "https://metadata.invalid/1.json".into(),
            seq: None,
        }
    }
    #[test]
    fn transfer_revokes_previous_holder_and_grants_new_holder() {
        let previous = Pubkey::new_unique();
        let next = Pubkey::new_unique();
        let collection = Pubkey::new_unique();
        let mut nft = asset(previous, collection);
        assert!(validate_core_owner(&nft, &previous, &collection).is_ok());
        nft.owner = next;
        assert!(validate_core_owner(&nft, &previous, &collection).is_err());
        assert!(validate_core_owner(&nft, &next, &collection).is_ok());
    }
    #[test]
    fn copied_metadata_or_wrong_core_account_cannot_unlock_a_vault() {
        let owner = Pubkey::new_unique();
        let collection = Pubkey::new_unique();
        let mut nft = asset(owner, Pubkey::new_unique());
        assert!(validate_core_owner(&nft, &owner, &collection).is_err());
        nft.update_authority = UpdateAuthority::Address(collection);
        assert!(validate_core_owner(&nft, &owner, &collection).is_err());
        nft.update_authority = UpdateAuthority::Collection(collection);
        nft.key = CoreKey::CollectionV1;
        assert!(validate_core_owner(&nft, &owner, &collection).is_err());
    }
    #[test]
    fn serialized_receipt_layout_matches_worker_decoder() {
        let vault = Vault {
            asset: Pubkey::new_unique(),
            serial: 523,
            active: true,
            minted: true,
            bump: 252,
            payer: Pubkey::new_unique(),
        };
        let mut bytes = vec![];
        vault.try_serialize(&mut bytes).unwrap();
        assert_eq!(bytes.len(), 77);
        assert_eq!(&bytes[8..40], vault.asset.as_ref());
        assert_eq!(u16::from_le_bytes([bytes[40], bytes[41]]), 523);
        assert_eq!(&bytes[42..45], &[1, 1, 252]);
        assert_eq!(&bytes[45..77], vault.payer.as_ref());
    }
}

use anchor_lang::prelude::*;
use anchor_lang::solana_program::program::invoke_signed;
use anchor_lang::solana_program::system_instruction;
use anchor_spl::token_interface::Mint;

use crate::constants::*;
use crate::errors::FairError;
use crate::state::{
    Config, LaunchReceipt, LegacyVaultDrain, MotherRelaunchReceipt, RetiredToken, TokenConfig,
};

/// One-shot, program-wide mother relaunch. Initializes the fixed-seed receipt PDA and the
/// old mother's permanent retirement marker, poisons the old TokenConfig, clears the mother
/// slot and resets vesting/dividend counters. The receipt PDA cannot be closed or re-initialized,
/// so no second reset is possible anywhere in the program.
#[derive(Accounts)]
pub struct RetireOldMotherAndRelaunch<'info> {
    #[account(mut)]
    pub admin: Signer<'info>,

    #[account(
        mut,
        seeds = [CONFIG_SEED],
        bump = config.bump,
        has_one = admin @ FairError::Unauthorized
    )]
    pub config: Account<'info, Config>,

    #[account(address = config.mother_mint @ FairError::MotherMintMissing)]
    pub old_mother_mint: InterfaceAccount<'info, Mint>,

    #[account(
        mut,
        seeds = [TOKEN_CONFIG_SEED, old_mother_mint.key().as_ref()],
        bump = old_mother_token_config.bump,
        constraint = old_mother_token_config.mint == old_mother_mint.key() @ FairError::InvalidParameter
    )]
    pub old_mother_token_config: Account<'info, TokenConfig>,

    #[account(
        mut,
        seeds = [LAUNCH_RECEIPT_SEED, old_mother_mint.key().as_ref()],
        bump = old_mother_launch_receipt.bump,
        constraint = old_mother_launch_receipt.mint == old_mother_mint.key() @ FairError::InvalidParameter
    )]
    pub old_mother_launch_receipt: Account<'info, LaunchReceipt>,

    #[account(
        init,
        payer = admin,
        space = 8 + MotherRelaunchReceipt::INIT_SPACE,
        seeds = [MOTHER_RELAUNCH_RECEIPT_SEED],
        bump
    )]
    pub mother_relaunch_receipt: Account<'info, MotherRelaunchReceipt>,

    #[account(
        init,
        payer = admin,
        space = 8 + RetiredToken::INIT_SPACE,
        seeds = [RETIRED_TOKEN_SEED, old_mother_mint.key().as_ref()],
        bump
    )]
    pub retired_token_old_mother: Account<'info, RetiredToken>,

    pub system_program: Program<'info, System>,
}

pub fn retire_old_mother_and_relaunch(
    ctx: Context<RetireOldMotherAndRelaunch>,
    new_mother_mint: Pubkey,
    new_dbc_config: Pubkey,
    zero_holder_report_hash: [u8; 32],
    zero_holder_slot: u64,
) -> Result<()> {
    let config = &ctx.accounts.config;
    require!(config.paused, FairError::ResetRequiresPause);

    let old_mint = ctx.accounts.old_mother_mint.key();
    let old_tc = &ctx.accounts.old_mother_token_config;
    require!(old_tc.is_mother, FairError::InvalidParameter);
    require!(!old_tc.migrated, FairError::InvalidParameter);
    require!(!old_tc.is_retired(), FairError::TokenRetired);

    let old_tc_ai = old_tc.to_account_info();
    let rent_min = Rent::get()?.minimum_balance(old_tc_ai.data_len());
    require_eq!(
        old_tc_ai.lamports(),
        rent_min,
        FairError::TokenConfigHasExcess
    );

    require!(
        ctx.accounts.old_mother_launch_receipt.is_mother
            && ctx.accounts.old_mother_launch_receipt.mint == old_mint,
        FairError::InvalidParameter
    );
    require_eq!(config.dev_released, 0, FairError::InvalidParameter);
    require_eq!(config.dividend_outstanding, 0, FairError::InvalidParameter);

    require!(new_mother_mint != Pubkey::default(), FairError::InvalidParameter);
    require_keys_neq!(new_mother_mint, old_mint, FairError::InvalidParameter);
    require!(new_dbc_config != Pubkey::default(), FairError::InvalidParameter);
    require!(
        zero_holder_report_hash != [0u8; 32] && zero_holder_slot > 0,
        FairError::InvalidZeroHolderProof
    );

    let now = Clock::get()?.unix_timestamp;

    let receipt = &mut ctx.accounts.mother_relaunch_receipt;
    receipt.old_mother_mint = old_mint;
    receipt.new_mother_mint = new_mother_mint;
    receipt.new_dbc_config = new_dbc_config;
    receipt.zero_holder_report_hash = zero_holder_report_hash;
    receipt.zero_holder_slot = zero_holder_slot;
    receipt.retired_at = now;
    receipt.bump = ctx.bumps.mother_relaunch_receipt;

    ctx.accounts.old_mother_token_config.retire();
    ctx.accounts.old_mother_launch_receipt.is_mother = false;

    let retired = &mut ctx.accounts.retired_token_old_mother;
    retired.mint = old_mint;
    retired.retired_at = now;
    retired.bump = ctx.bumps.retired_token_old_mother;

    let config = &mut ctx.accounts.config;
    config.mother_mint = Pubkey::default();
    config.mother_created_at = 0;
    config.dev_released = 0;
    // paused intentionally stays true until the operator completes the forward rollout.

    emit!(MotherRelaunched {
        old_mother_mint: old_mint,
        new_mother_mint,
        new_dbc_config,
    });
    Ok(())
}

/// Permanently retire a mint: initialize its fixed-seed RetiredToken marker and poison its
/// TokenConfig when one exists. The marker can never be closed, so each mint is retired once.
/// Historical test-pool mints that never registered a TokenConfig can be retired by passing
/// their empty TokenConfig PDA.
#[derive(Accounts)]
pub struct RetireToken<'info> {
    #[account(mut)]
    pub admin: Signer<'info>,

    #[account(
        seeds = [CONFIG_SEED],
        bump = config.bump,
        has_one = admin @ FairError::Unauthorized
    )]
    pub config: Account<'info, Config>,

    /// CHECK: mint address to retire; only its public key is used, so historical test-pool
    /// mints are supported without assuming a particular token program.
    pub mint: UncheckedAccount<'info>,

    /// TokenConfig PDA for the mint. Existing configs (old mother/subtokens) are poisoned in
    /// place; historical test-pool mints with no TokenConfig get a permanent poisoned config so
    /// create_child_token can never initialize one for a retired mint.
    #[account(
        init_if_needed,
        payer = admin,
        space = 8 + TokenConfig::INIT_SPACE,
        seeds = [TOKEN_CONFIG_SEED, mint.key().as_ref()],
        bump
    )]
    pub token_config: Account<'info, TokenConfig>,

    #[account(
        init,
        payer = admin,
        space = 8 + RetiredToken::INIT_SPACE,
        seeds = [RETIRED_TOKEN_SEED, mint.key().as_ref()],
        bump
    )]
    pub retired_token: Account<'info, RetiredToken>,

    pub system_program: Program<'info, System>,
}

pub fn retire_token(ctx: Context<RetireToken>, mint: Pubkey) -> Result<()> {
    require_keys_eq!(mint, ctx.accounts.mint.key(), FairError::InvalidParameter);
    require!(mint != Pubkey::default(), FairError::InvalidParameter);
    require_keys_neq!(
        mint,
        ctx.accounts.config.mother_mint,
        FairError::InvalidParameter
    );

    let now = Clock::get()?.unix_timestamp;
    let tc = &mut ctx.accounts.token_config;
    if tc.mint == Pubkey::default() {
        // init_if_needed just created this account for a historical test-pool mint that never
        // had a TokenConfig. Fill the identity fields, then poison it below.
        tc.mint = mint;
        tc.init_at = now;
        tc.bump = ctx.bumps.token_config;
    }
    require_keys_eq!(tc.mint, mint, FairError::InvalidParameter);
    tc.retire();

    let retired = &mut ctx.accounts.retired_token;
    retired.mint = mint;
    retired.retired_at = now;
    retired.bump = ctx.bumps.retired_token;

    emit!(TokenRetired { mint });
    Ok(())
}

/// One-shot pre-reset drain of the legacy protocol vaults (burn, dividend, liquidity) to
/// config.admin. Only rent-exempt minimum balances remain in each System-owned vault PDA.
/// It is unavailable once the relaunch receipt exists and never touches old pool vaults or
/// old token accounts.
#[derive(Accounts)]
pub struct DrainLegacyVaults<'info> {
    #[account(mut)]
    pub admin: Signer<'info>,

    #[account(
        seeds = [CONFIG_SEED],
        bump = config.bump,
        has_one = admin @ FairError::Unauthorized
    )]
    pub config: Account<'info, Config>,

    #[account(
        init,
        payer = admin,
        space = 8 + LegacyVaultDrain::INIT_SPACE,
        seeds = [LEGACY_VAULT_DRAIN_SEED],
        bump
    )]
    pub legacy_vault_drain: Account<'info, LegacyVaultDrain>,

    /// CHECK: singleton relaunch receipt PDA; must still be uninitialized before reset.
    #[account(seeds = [MOTHER_RELAUNCH_RECEIPT_SEED], bump)]
    pub mother_relaunch_receipt: UncheckedAccount<'info>,

    /// CHECK: burn vault, a System-owned PDA fixed by config
    #[account(
        mut,
        seeds = [BURN_VAULT_SEED],
        bump,
        address = config.burn_vault @ FairError::VaultMismatch
    )]
    pub burn_vault: UncheckedAccount<'info>,

    /// CHECK: dividend vault, a System-owned PDA fixed by config
    #[account(
        mut,
        seeds = [DIVIDEND_VAULT_SEED],
        bump,
        address = config.dividend_vault @ FairError::VaultMismatch
    )]
    pub dividend_vault: UncheckedAccount<'info>,

    /// CHECK: liquidity vault, a System-owned PDA fixed by config
    #[account(
        mut,
        seeds = [LIQ_VAULT_SEED],
        bump,
        address = config.liq_vault @ FairError::VaultMismatch
    )]
    pub liq_vault: UncheckedAccount<'info>,

    pub system_program: Program<'info, System>,
}

pub fn drain_legacy_vaults(ctx: Context<DrainLegacyVaults>) -> Result<()> {
    let receipt_ai = ctx.accounts.mother_relaunch_receipt.to_account_info();
    require!(
        receipt_ai.owner == &anchor_lang::system_program::ID && receipt_ai.data_is_empty(),
        FairError::LegacyDrainClosed
    );

    let rent = Rent::get()?;
    let burn_amount = drain_one_vault(
        &ctx.accounts.burn_vault,
        &ctx.accounts.admin.to_account_info(),
        &ctx.accounts.system_program.to_account_info(),
        &[BURN_VAULT_SEED, &[ctx.bumps.burn_vault]],
        &rent,
    )?;
    let dividend_amount = drain_one_vault(
        &ctx.accounts.dividend_vault,
        &ctx.accounts.admin.to_account_info(),
        &ctx.accounts.system_program.to_account_info(),
        &[DIVIDEND_VAULT_SEED, &[ctx.bumps.dividend_vault]],
        &rent,
    )?;
    let liq_amount = drain_one_vault(
        &ctx.accounts.liq_vault,
        &ctx.accounts.admin.to_account_info(),
        &ctx.accounts.system_program.to_account_info(),
        &[LIQ_VAULT_SEED, &[ctx.bumps.liq_vault]],
        &rent,
    )?;

    let now = Clock::get()?.unix_timestamp;
    let drain = &mut ctx.accounts.legacy_vault_drain;
    drain.drained_by = ctx.accounts.admin.key();
    drain.burn_lamports = burn_amount;
    drain.dividend_lamports = dividend_amount;
    drain.liq_lamports = liq_amount;
    drain.drained_at = now;
    drain.bump = ctx.bumps.legacy_vault_drain;

    emit!(LegacyVaultsDrained {
        admin: ctx.accounts.admin.key(),
        burn_lamports: burn_amount,
        dividend_lamports: dividend_amount,
        liq_lamports: liq_amount,
    });
    Ok(())
}

fn drain_one_vault<'info>(
    vault: &UncheckedAccount<'info>,
    admin: &AccountInfo<'info>,
    system_program: &AccountInfo<'info>,
    seeds: &[&[u8]],
    rent: &Rent,
) -> Result<u64> {
    let vault_ai = vault.to_account_info();
    let min = rent.minimum_balance(vault_ai.data_len());
    let balance = vault_ai.lamports();
    require!(balance >= min, FairError::InsufficientVaultBalance);
    let excess = balance.saturating_sub(min);
    if excess > 0 {
        let signer: &[&[&[u8]]] = &[seeds];
        invoke_signed(
            &system_instruction::transfer(&vault_ai.key(), admin.key, excess),
            &[vault_ai.clone(), admin.clone(), system_program.clone()],
            signer,
        )?;
    }
    require_eq!(
        vault_ai.lamports(),
        min,
        FairError::LegacyVaultsNotEmpty
    );
    Ok(excess)
}

#[event]
pub struct MotherRelaunched {
    pub old_mother_mint: Pubkey,
    pub new_mother_mint: Pubkey,
    pub new_dbc_config: Pubkey,
}

#[event]
pub struct TokenRetired {
    pub mint: Pubkey,
}

#[event]
pub struct LegacyVaultsDrained {
    pub admin: Pubkey,
    pub burn_lamports: u64,
    pub dividend_lamports: u64,
    pub liq_lamports: u64,
}
use anchor_lang::prelude::*;
use anchor_lang::solana_program::instruction::{AccountMeta, Instruction};
use anchor_lang::solana_program::program::invoke_signed;
use anchor_spl::associated_token::{
    get_associated_token_address_with_program_id, AssociatedToken,
};
use anchor_spl::token_interface::{Mint, TokenInterface};

use crate::constants::*;
use crate::errors::FairError;
use crate::instructions::fees::{child_fee_recipient, ensure_ata};
use crate::state::{
    AllowedDamm, AllowedDammVesting, Config, DeadPoolNotice, DeadPoolReceipt, DeadPoolStreak,
    TokenConfig, VestingBinding,
};
use crate::utils::{
    burn_signed, close_account_signed, move_lamports, pubkey_at, split_bps, u128_at, u64_at,
    verify_damm_pool,
};

fn rix(program: Pubkey, data: Vec<u8>, accounts: Vec<AccountMeta>) -> Instruction {
    Instruction {
        program_id: program,
        accounts,
        data,
    }
}

fn read_token(data: &[u8]) -> Result<(Pubkey, Pubkey, u64)> {
    require!(data.len() >= WSOL_ACCOUNT_LEN, FairError::InvalidParameter);
    Ok((
        pubkey_at(data, 0)?,
        pubkey_at(data, 32)?,
        u64_at(data, 64)?,
    ))
}

fn read_mint_decimals(data: &[u8]) -> Result<u8> {
    require!(data.len() >= 82, FairError::InvalidParameter);
    Ok(data[44])
}

fn token_like(k: &Pubkey) -> bool {
    *k == anchor_spl::token::ID || *k == anchor_spl::token_2022::ID
}

fn check_allowed_vesting(
    key: &Pubkey,
    v: &AllowedDammVesting,
) -> Result<()> {
    let (expected, _) = Pubkey::find_program_address(
        &[
            ALLOWED_DAMM_VESTING_SEED,
            v.dbc_program.as_ref(),
            v.dbc_config.as_ref(),
        ],
        &crate::ID,
    );
    require_keys_eq!(*key, expected, FairError::NotVestingPool);
    Ok(())
}

fn check_pool_and_vaults(
    a: &AllowedDamm,
    pool_key: &Pubkey,
    pool_owner: &Pubkey,
    pool_data: &[u8],
    mint_key: &Pubkey,
    vault_a_key: &Pubkey,
    vault_b_key: &Pubkey,
) -> Result<()> {
    verify_damm_pool(a, pool_owner, mint_key, pool_key, pool_data)?;
    require_keys_eq!(
        pubkey_at(pool_data, a.pool_token_a_mint_off as usize)?,
        *mint_key,
        FairError::CurveShapeMismatch
    );
    require_keys_eq!(
        pubkey_at(pool_data, a.pool_token_b_mint_off as usize)?,
        WSOL_MINT,
        FairError::CurveShapeMismatch
    );
    require_keys_eq!(
        pubkey_at(pool_data, a.pool_token_a_vault_off as usize)?,
        *vault_a_key,
        FairError::VaultMismatch
    );
    require_keys_eq!(
        pubkey_at(pool_data, a.pool_token_b_vault_off as usize)?,
        *vault_b_key,
        FairError::VaultMismatch
    );
    require!(
        pool_data.get(a.pool_collect_fee_mode_off as usize).copied()
            == Some(a.collect_fee_mode_only_b),
        FairError::CurveShapeMismatch
    );
    Ok(())
}

// ---------------------------------------------------------------- check_dead_pool

#[derive(Accounts)]
pub struct CheckDeadPool<'info> {
    #[account(seeds = [CONFIG_SEED], bump = config.bump)]
    pub config: Box<Account<'info, Config>>,

    #[account(mut)]
    pub caller: Signer<'info>,

    #[account(
        seeds = [TOKEN_CONFIG_SEED, mint.key().as_ref()],
        bump = token_config.bump,
        constraint = token_config.mint == mint.key() @ FairError::InvalidParameter
    )]
    pub token_config: Box<Account<'info, TokenConfig>>,

    #[account(
        seeds = [VESTING_BINDING_SEED, token_config.key().as_ref()],
        bump = vesting_binding.bump
    )]
    pub vesting_binding: Box<Account<'info, VestingBinding>>,

    #[account(
        mut,
        seeds = [DEAD_POOL_STREAK_SEED, token_config.key().as_ref()],
        bump = dead_pool_streak.bump
    )]
    pub dead_pool_streak: Box<Account<'info, DeadPoolStreak>>,

    #[account(address = token_config.mint @ FairError::InvalidParameter)]
    pub mint: Box<InterfaceAccount<'info, Mint>>,

    #[account(
        seeds = [ALLOWED_DAMM_SEED, damm_program.key().as_ref(), allowed_damm.migration_config.as_ref()],
        bump = allowed_damm.bump
    )]
    pub allowed_damm: Box<Account<'info, AllowedDamm>>,

    #[account(
        seeds = [ALLOWED_DAMM_VESTING_SEED, allowed_damm_vesting.dbc_program.as_ref(), allowed_damm_vesting.dbc_config.as_ref()],
        bump = allowed_damm_vesting.bump
    )]
    pub allowed_damm_vesting: Box<Account<'info, AllowedDammVesting>>,

    /// CHECK: external AMM program
    pub damm_program: UncheckedAccount<'info>,

    /// CHECK: pool
    pub pool: UncheckedAccount<'info>,

    /// CHECK: pool base vault
    pub token_a_vault: UncheckedAccount<'info>,
}

pub fn check_dead_pool(ctx: Context<CheckDeadPool>) -> Result<()> {
    require!(!ctx.accounts.config.paused, FairError::Paused);
    require!(
        !ctx.accounts.token_config.is_mother,
        FairError::MotherNotReclaimable
    );
    require!(
        ctx.accounts.token_config.is_retired() == false,
        FairError::TokenRetired
    );
    require!(ctx.accounts.token_config.migrated, FairError::PoolNotBound);
    require!(
        ctx.accounts.token_config.pool == ctx.accounts.pool.key(),
        FairError::PoolNotBound
    );

    let v = &ctx.accounts.allowed_damm_vesting;
    check_allowed_vesting(&ctx.accounts.allowed_damm_vesting.key(), v)?;
    require_keys_eq!(
        v.dbc_config,
        ctx.accounts.token_config.curve_config,
        FairError::DbcConfigMismatch
    );
    require_keys_eq!(v.program, ctx.accounts.damm_program.key(), FairError::NotVestingPool);
    require_keys_eq!(
        v.migration_config,
        ctx.accounts.allowed_damm.migration_config,
        FairError::NotVestingPool
    );

    let b = &ctx.accounts.vesting_binding;
    let tc_key = ctx.accounts.token_config.key();
    require_keys_eq!(b.token_config, tc_key, FairError::VestingBindingMissing);
    require_keys_eq!(
        b.mint,
        ctx.accounts.token_config.mint,
        FairError::VestingBindingMissing
    );
    require_keys_eq!(
        b.pool,
        ctx.accounts.token_config.pool,
        FairError::VestingBindingMissing
    );
    require_keys_eq!(
        b.position,
        ctx.accounts.token_config.position,
        FairError::VestingBindingMissing
    );
    require_keys_eq!(
        b.position_nft,
        ctx.accounts.token_config.position_nft,
        FairError::VestingBindingMissing
    );

    let st = &ctx.accounts.dead_pool_streak;
    require_keys_eq!(st.token_config, tc_key, FairError::DeadPoolStreakMissing);
    require_keys_eq!(
        st.pool,
        ctx.accounts.token_config.pool,
        FairError::DeadPoolStreakMissing
    );

    let pool_key = ctx.accounts.pool.key();
    let pool_data = ctx.accounts.pool.try_borrow_data()?;
    let vault_data = ctx.accounts.token_a_vault.try_borrow_data()?;
    let (vault_mint, _vault_owner, base_balance) = read_token(&vault_data)?;
    require_keys_eq!(
        vault_mint,
        ctx.accounts.token_config.mint,
        FairError::VaultMismatch
    );
    verify_damm_pool(
        &ctx.accounts.allowed_damm,
        ctx.accounts.pool.owner,
        &ctx.accounts.token_config.mint,
        &pool_key,
        &pool_data,
    )?;
    require_keys_eq!(
        pubkey_at(&pool_data, ctx.accounts.allowed_damm.pool_token_a_vault_off as usize)?,
        ctx.accounts.token_a_vault.key(),
        FairError::VaultMismatch
    );
    require_keys_eq!(
        pubkey_at(&pool_data, ctx.accounts.allowed_damm.pool_token_a_mint_off as usize)?,
        ctx.accounts.token_config.mint,
        FairError::CurveShapeMismatch
    );

    let now = Clock::get()?.unix_timestamp;
    require!(now >= b.graduated_at, FairError::VestingBindingMissing);

    let supply = ctx.accounts.mint.supply;
    require!(supply > 0, FairError::InvalidParameter);
    let ratio: u128 = (base_balance as u128)
        .checked_mul(BPS_DENOM as u128)
        .ok_or(FairError::MathOverflow)?
        / (supply as u128);
    let ratio_bps = ratio.min(u16::MAX as u128) as u16;

    let st = &mut ctx.accounts.dead_pool_streak;
    if st.qualified_at != 0 {
        return Ok(());
    }

    if ratio >= DEAD_POOL_MIN_BPS as u128 {
        if st.streak_start == 0
            || st.last_checkpoint == 0
            || now.saturating_sub(st.last_checkpoint) > DEAD_POOL_CHECKPOINT_MAX_GAP_SECS
        {
            st.streak_start = now;
        }
        st.last_checkpoint = now;
        st.last_ratio_bps = ratio_bps;
        if now.saturating_sub(st.streak_start) >= DEAD_POOL_STREAK_SECS {
            st.qualified_at = now;
            emit!(DeadPoolQualified {
                mint: ctx.accounts.token_config.mint,
                pool: ctx.accounts.token_config.pool,
                streak_start: st.streak_start,
                qualified_at: st.qualified_at,
                ratio_bps,
            });
        }
        emit!(DeadPoolStreakUpdated {
            mint: ctx.accounts.token_config.mint,
            pool: ctx.accounts.token_config.pool,
            streak_start: st.streak_start,
            last_checkpoint: st.last_checkpoint,
            ratio_bps,
        });
    } else {
        st.streak_start = 0;
        st.last_checkpoint = now;
        st.last_ratio_bps = ratio_bps;
        emit!(DeadPoolStreakReset {
            mint: ctx.accounts.token_config.mint,
            pool: ctx.accounts.token_config.pool,
            ratio_bps,
        });
    }
    Ok(())
}

// ---------------------------------------------------------------- announce_dead_pool

#[derive(Accounts)]
pub struct AnnounceDeadPool<'info> {
    #[account(seeds = [CONFIG_SEED], bump = config.bump)]
    pub config: Box<Account<'info, Config>>,

    #[account(mut)]
    pub payer: Signer<'info>,

    #[account(
        seeds = [TOKEN_CONFIG_SEED, mint.key().as_ref()],
        bump = token_config.bump,
        constraint = token_config.mint == mint.key() @ FairError::InvalidParameter
    )]
    pub token_config: Box<Account<'info, TokenConfig>>,

    #[account(address = token_config.mint @ FairError::InvalidParameter)]
    pub mint: Box<InterfaceAccount<'info, Mint>>,

    #[account(
        seeds = [VESTING_BINDING_SEED, token_config.key().as_ref()],
        bump = vesting_binding.bump
    )]
    pub vesting_binding: Box<Account<'info, VestingBinding>>,

    #[account(
        seeds = [DEAD_POOL_STREAK_SEED, token_config.key().as_ref()],
        bump = dead_pool_streak.bump
    )]
    pub dead_pool_streak: Box<Account<'info, DeadPoolStreak>>,

    #[account(
        seeds = [ALLOWED_DAMM_VESTING_SEED, allowed_damm_vesting.dbc_program.as_ref(), allowed_damm_vesting.dbc_config.as_ref()],
        bump = allowed_damm_vesting.bump
    )]
    pub allowed_damm_vesting: Box<Account<'info, AllowedDammVesting>>,

    #[account(
        init,
        payer = payer,
        space = 8 + DeadPoolNotice::INIT_SPACE,
        seeds = [DEAD_POOL_NOTICE_SEED, token_config.key().as_ref()],
        bump
    )]
    pub dead_pool_notice: Box<Account<'info, DeadPoolNotice>>,

    pub system_program: Program<'info, System>,
}

pub fn announce_dead_pool(ctx: Context<AnnounceDeadPool>) -> Result<()> {
    require!(!ctx.accounts.config.paused, FairError::Paused);
    let v = &ctx.accounts.allowed_damm_vesting;
    check_allowed_vesting(&ctx.accounts.allowed_damm_vesting.key(), v)?;
    require_keys_eq!(
        v.dbc_config,
        ctx.accounts.token_config.curve_config,
        FairError::DbcConfigMismatch
    );
    require!(v.reclaim_active, FairError::DeadPoolReclaimPaused);
    require!(
        !ctx.accounts.token_config.is_mother,
        FairError::MotherNotReclaimable
    );
    require!(
        !ctx.accounts.token_config.is_retired(),
        FairError::TokenRetired
    );
    require!(ctx.accounts.token_config.migrated, FairError::PoolNotBound);

    let tc_key = ctx.accounts.token_config.key();
    let b = &ctx.accounts.vesting_binding;
    require_keys_eq!(b.token_config, tc_key, FairError::VestingBindingMissing);
    require_keys_eq!(b.mint, ctx.accounts.mint.key(), FairError::VestingBindingMissing);
    require_keys_eq!(
        b.pool,
        ctx.accounts.token_config.pool,
        FairError::VestingBindingMissing
    );
    require_keys_eq!(
        b.position,
        ctx.accounts.token_config.position,
        FairError::VestingBindingMissing
    );
    require_keys_eq!(
        b.position_nft,
        ctx.accounts.token_config.position_nft,
        FairError::VestingBindingMissing
    );

    let st = &ctx.accounts.dead_pool_streak;
    require_keys_eq!(st.token_config, tc_key, FairError::DeadPoolStreakMissing);
    require_keys_eq!(
        st.pool,
        ctx.accounts.token_config.pool,
        FairError::DeadPoolStreakMissing
    );
    require!(st.qualified_at != 0, FairError::DeadPoolNotQualified);

    let now = Clock::get()?.unix_timestamp;
    let notice = &mut ctx.accounts.dead_pool_notice;
    notice.token_config = tc_key;
    notice.mint = ctx.accounts.mint.key();
    notice.pool = ctx.accounts.token_config.pool;
    notice.position = ctx.accounts.token_config.position;
    notice.graduated_at = b.graduated_at;
    notice.streak_start = st.streak_start;
    notice.qualified_at = st.qualified_at;
    notice.ratio_bps_at_qualified = st.last_ratio_bps;
    notice.announced_at = now;
    notice.announced_by = ctx.accounts.payer.key();
    notice.bump = ctx.bumps.dead_pool_notice;

    emit!(DeadPoolAnnounced {
        mint: notice.mint,
        pool: notice.pool,
        qualified_at: notice.qualified_at,
        announced_at: notice.announced_at,
        announced_by: notice.announced_by,
    });
    Ok(())
}

// ---------------------------------------------------------------- reclaim_dead_pool

#[derive(Accounts)]
pub struct ReclaimDeadPool<'info> {
    #[account(seeds = [CONFIG_SEED], bump = config.bump)]
    pub config: Box<Account<'info, Config>>,

    #[account(mut)]
    pub caller: Signer<'info>,

    #[account(
        mut,
        seeds = [TOKEN_CONFIG_SEED, mint.key().as_ref()],
        bump = token_config.bump,
        constraint = token_config.mint == mint.key() @ FairError::InvalidParameter
    )]
    pub token_config: Box<Account<'info, TokenConfig>>,

    /// CHECK: receives only the 85% trading fee; must equal the ExitMode recipient checked in the handler
    #[account(mut)]
    pub creator_recipient: UncheckedAccount<'info>,

    #[account(address = token_config.mint @ FairError::InvalidParameter)]
    pub mint: Box<InterfaceAccount<'info, Mint>>,

    #[account(
        seeds = [VESTING_BINDING_SEED, token_config.key().as_ref()],
        bump = vesting_binding.bump
    )]
    pub vesting_binding: Box<Account<'info, VestingBinding>>,

    #[account(
        seeds = [DEAD_POOL_STREAK_SEED, token_config.key().as_ref()],
        bump = dead_pool_streak.bump
    )]
    pub dead_pool_streak: Box<Account<'info, DeadPoolStreak>>,

    #[account(
        seeds = [ALLOWED_DAMM_SEED, damm_program.key().as_ref(), allowed_damm.migration_config.as_ref()],
        bump = allowed_damm.bump
    )]
    pub allowed_damm: Box<Account<'info, AllowedDamm>>,

    #[account(
        seeds = [ALLOWED_DAMM_VESTING_SEED, allowed_damm_vesting.dbc_program.as_ref(), allowed_damm_vesting.dbc_config.as_ref()],
        bump = allowed_damm_vesting.bump
    )]
    pub allowed_damm_vesting: Box<Account<'info, AllowedDammVesting>>,

    /// CHECK: external AMM program
    pub damm_program: UncheckedAccount<'info>,

    /// CHECK: pool
    #[account(mut)]
    pub pool: UncheckedAccount<'info>,

    /// CHECK: protocol position
    #[account(mut)]
    pub position: UncheckedAccount<'info>,

    #[account(mut, address = token_config.position_nft @ FairError::InvalidParameter)]
    pub position_nft_mint: Box<InterfaceAccount<'info, Mint>>,

    /// CHECK: NFT holding account
    #[account(mut)]
    pub position_nft_account: UncheckedAccount<'info>,

    /// CHECK: DAMM pool authority PDA
    pub pool_authority: UncheckedAccount<'info>,

    /// CHECK: pool base vault
    #[account(mut)]
    pub token_a_vault: UncheckedAccount<'info>,

    /// CHECK: pool WSOL vault
    #[account(mut)]
    pub token_b_vault: UncheckedAccount<'info>,

    #[account(mut, address = token_config.mint @ FairError::InvalidParameter)]
    pub token_a_mint: Box<InterfaceAccount<'info, Mint>>,

    #[account(address = WSOL_MINT)]
    pub token_b_mint: Box<InterfaceAccount<'info, Mint>>,

    /// CHECK: token_config base ATA; may be pre-funded
    #[account(mut)]
    pub token_a_account: UncheckedAccount<'info>,

    /// CHECK: token_config WSOL ATA; may be pre-funded
    #[account(mut)]
    pub token_b_account: UncheckedAccount<'info>,

    /// CHECK: burn vault
    #[account(mut, address = config.burn_vault @ FairError::VaultMismatch)]
    pub burn_vault: UncheckedAccount<'info>,

    /// CHECK: dividend vault
    #[account(mut, address = config.dividend_vault @ FairError::VaultMismatch)]
    pub dividend_vault: UncheckedAccount<'info>,

    /// CHECK: liquidity vault
    #[account(mut, address = config.liq_vault @ FairError::VaultMismatch)]
    pub liq_vault: UncheckedAccount<'info>,

    /// CHECK: operations vault
    #[account(mut, address = config.ops_vault @ FairError::VaultMismatch)]
    pub ops_vault: UncheckedAccount<'info>,

    #[account(
        seeds = [DEAD_POOL_NOTICE_SEED, token_config.key().as_ref()],
        bump = dead_pool_notice.bump
    )]
    pub dead_pool_notice: Box<Account<'info, DeadPoolNotice>>,

    #[account(
        init,
        payer = caller,
        space = 8 + DeadPoolReceipt::INIT_SPACE,
        seeds = [DEAD_POOL_RECEIPT_SEED, token_config.key().as_ref()],
        bump
    )]
    pub dead_pool_receipt: Box<Account<'info, DeadPoolReceipt>>,

    /// CHECK: DAMM event authority
    pub event_authority: UncheckedAccount<'info>,

    pub token_a_program: Interface<'info, TokenInterface>,
    pub token_b_program: Interface<'info, TokenInterface>,
    pub associated_token_program: Program<'info, AssociatedToken>,
    pub system_program: Program<'info, System>,
}

pub fn reclaim_dead_pool<'info>(
    ctx: Context<'_, '_, '_, 'info, ReclaimDeadPool<'info>>,
) -> Result<()> {
    require!(!ctx.accounts.config.paused, FairError::Paused);
    require!(
        !ctx.accounts.token_config.is_mother,
        FairError::MotherNotReclaimable
    );
    require!(
        !ctx.accounts.token_config.is_retired(),
        FairError::TokenRetired
    );
    require!(ctx.accounts.token_config.migrated, FairError::PoolNotBound);
    require_keys_eq!(
        ctx.accounts.token_a_program.key(),
        anchor_spl::token_2022::ID,
        FairError::InvalidParameter
    );
    require_keys_eq!(
        ctx.accounts.token_b_program.key(),
        anchor_spl::token::ID,
        FairError::InvalidParameter
    );

    let vkey = ctx.accounts.allowed_damm_vesting.key();
    let v = &ctx.accounts.allowed_damm_vesting;
    check_allowed_vesting(&vkey, v)?;
    require_keys_eq!(
        v.dbc_config,
        ctx.accounts.token_config.curve_config,
        FairError::DbcConfigMismatch
    );
    let expected_fee_recipient =
        child_fee_recipient(&ctx.accounts.token_config, &ctx.accounts.config);
    require_keys_eq!(
        ctx.accounts.creator_recipient.key(),
        expected_fee_recipient,
        FairError::InvalidExitMode
    );
    require!(v.reclaim_active, FairError::DeadPoolReclaimPaused);
    require_keys_eq!(v.program, ctx.accounts.damm_program.key(), FairError::NotVestingPool);
    require_keys_eq!(
        v.migration_config,
        ctx.accounts.allowed_damm.migration_config,
        FairError::NotVestingPool
    );

    let tc_key = ctx.accounts.token_config.key();
    let mint_key = ctx.accounts.mint.key();
    let pool_key = ctx.accounts.pool.key();
    let position_key = ctx.accounts.position.key();
    let nft_mint_key = ctx.accounts.position_nft_mint.key();

    require_keys_eq!(ctx.accounts.token_config.pool, pool_key, FairError::PoolNotBound);
    require_keys_eq!(
        ctx.accounts.token_config.position,
        position_key,
        FairError::PoolNotBound
    );
    require_keys_eq!(
        ctx.accounts.token_config.position_nft,
        nft_mint_key,
        FairError::PoolNotBound
    );

    let b = &ctx.accounts.vesting_binding;
    require_keys_eq!(b.token_config, tc_key, FairError::VestingBindingMissing);
    require_keys_eq!(b.mint, mint_key, FairError::VestingBindingMissing);
    require_keys_eq!(b.pool, pool_key, FairError::VestingBindingMissing);
    require_keys_eq!(b.position, position_key, FairError::VestingBindingMissing);
    require_keys_eq!(b.position_nft, nft_mint_key, FairError::VestingBindingMissing);

    let st = &ctx.accounts.dead_pool_streak;
    require_keys_eq!(st.token_config, tc_key, FairError::DeadPoolStreakMissing);
    require_keys_eq!(st.pool, pool_key, FairError::DeadPoolStreakMissing);
    require!(st.qualified_at != 0, FairError::DeadPoolNotQualified);

    let notice = &ctx.accounts.dead_pool_notice;
    require_keys_eq!(notice.token_config, tc_key, FairError::DeadPoolNoticeMissing);
    require_keys_eq!(notice.mint, mint_key, FairError::DeadPoolNoticeMissing);
    require_keys_eq!(notice.pool, pool_key, FairError::DeadPoolNoticeMissing);
    require_keys_eq!(notice.position, position_key, FairError::DeadPoolNoticeMissing);
    require_eq!(
        notice.graduated_at,
        b.graduated_at,
        FairError::DeadPoolNoticeMissing
    );
    require_eq!(
        notice.qualified_at,
        st.qualified_at,
        FairError::DeadPoolNoticeMissing
    );
    require_eq!(
        notice.ratio_bps_at_qualified,
        st.last_ratio_bps,
        FairError::DeadPoolNoticeMissing
    );
    let now = Clock::get()?.unix_timestamp;
    require!(
        now >= notice
            .announced_at
            .checked_add(DEAD_POOL_EXIT_WINDOW_SECS)
            .ok_or(FairError::MathOverflow)?,
        FairError::DeadPoolExitWindowNotElapsed
    );

    // Pool and vault shape.
    let pool_owner = *ctx.accounts.pool.owner;
    let pool_data = ctx.accounts.pool.try_borrow_data()?;
    check_pool_and_vaults(
        &ctx.accounts.allowed_damm,
        &pool_key,
        &pool_owner,
        &pool_data,
        &mint_key,
        &ctx.accounts.token_a_vault.key(),
        &ctx.accounts.token_b_vault.key(),
    )?;
    // Snapshot reward slots before any CPI; never hold the pool data borrow
    // across an instruction that mutates the pool.
    let reward_count = v.reward_info_count as usize;
    let mut reward_slots: Vec<(bool, Pubkey, Pubkey)> = Vec::with_capacity(reward_count);
    for i in 0..reward_count {
        let stride = v.reward_info_stride as usize;
        let reward_off = (v.pool_reward_infos_off as usize)
            .checked_add(i.checked_mul(stride).ok_or(FairError::MathOverflow)?)
            .ok_or(FairError::MathOverflow)?;
        let stride_end = reward_off
            .checked_add(stride)
            .ok_or(FairError::MathOverflow)?;
        let init_end = reward_off
            .checked_add(v.reward_info_initialized_off as usize)
            .and_then(|x| x.checked_add(1))
            .ok_or(FairError::MathOverflow)?;
        let mint_end = reward_off
            .checked_add(v.reward_info_mint_off as usize)
            .and_then(|x| x.checked_add(32))
            .ok_or(FairError::MathOverflow)?;
        let vault_end = reward_off
            .checked_add(v.reward_info_vault_off as usize)
            .and_then(|x| x.checked_add(32))
            .ok_or(FairError::MathOverflow)?;
        require!(
            pool_data.len() >= stride_end
                && pool_data.len() >= init_end
                && pool_data.len() >= mint_end
                && pool_data.len() >= vault_end,
            FairError::CurveShapeMismatch
        );
        let initialized = pool_data
            .get(reward_off + v.reward_info_initialized_off as usize)
            .copied()
            .unwrap_or(0)
            != 0;
        let rm = pubkey_at(&pool_data, reward_off + v.reward_info_mint_off as usize)?;
        let rv = pubkey_at(&pool_data, reward_off + v.reward_info_vault_off as usize)?;
        reward_slots.push((initialized, rm, rv));
    }
    drop(pool_data);
    let pool_authority = Pubkey::find_program_address(
        &[DAMM_POOL_AUTHORITY_SEED],
        &ctx.accounts.damm_program.key(),
    )
    .0;
    require_keys_eq!(
        ctx.accounts.pool_authority.key(),
        pool_authority,
        FairError::CurveShapeMismatch
    );

    // Position / NFT ownership.
    require!(*ctx.accounts.position.owner == ctx.accounts.damm_program.key(), FairError::InvalidPosition);
    require!(ctx.accounts.position_nft_mint.decimals == 0, FairError::InvalidParameter);
    require!(ctx.accounts.position_nft_mint.supply == 1, FairError::InvalidParameter);
    let (expected_position, _) = Pubkey::find_program_address(
        &[DAMM_POSITION_SEED, nft_mint_key.as_ref()],
        &ctx.accounts.damm_program.key(),
    );
    require_keys_eq!(position_key, expected_position, FairError::InvalidPosition);
    {
        let data = ctx.accounts.position.try_borrow_data()?;
        require_keys_eq!(
            pubkey_at(&data, ctx.accounts.allowed_damm.position_pool_off as usize)?,
            pool_key,
            FairError::InvalidPosition
        );
        require!(
            data.len()
                >= (ctx.accounts.allowed_damm.position_locked_liq_off as usize)
                    .checked_add(32)
                    .ok_or(FairError::MathOverflow)?,
            FairError::CurveShapeMismatch
        );
        require_eq!(
            u128_at(&data, ctx.accounts.allowed_damm.position_locked_liq_off as usize)?,
            0,
            FairError::InvalidPosition
        );
    }
    {
        let data = ctx.accounts.position_nft_account.try_borrow_data()?;
        let (nft_mint, nft_owner, nft_amt) = read_token(&data)?;
        require_keys_eq!(nft_mint, nft_mint_key, FairError::InvalidPosition);
        require_keys_eq!(nft_owner, tc_key, FairError::InvalidPosition);
        require_eq!(nft_amt, 1, FairError::InvalidPosition);
        require!(
            *ctx.accounts.position_nft_account.owner == anchor_spl::token_2022::ID,
            FairError::InvalidPosition
        );
    }

    // Ensure token_config base / WSOL ATAs exist; pre-existing balances are allowed.
    let tc_bump = [ctx.accounts.token_config.bump];
    let tc_seeds: &[&[u8]] = &[TOKEN_CONFIG_SEED, mint_key.as_ref(), &tc_bump];
    let signer: &[&[&[u8]]] = &[tc_seeds];
    let base_ata = get_associated_token_address_with_program_id(
        &tc_key,
        &mint_key,
        ctx.accounts.token_a_program.key,
    );
    let wsol_ata = get_associated_token_address_with_program_id(
        &tc_key,
        &WSOL_MINT,
        ctx.accounts.token_b_program.key,
    );
    require_keys_eq!(ctx.accounts.token_a_account.key(), base_ata, FairError::VaultMismatch);
    require_keys_eq!(ctx.accounts.token_b_account.key(), wsol_ata, FairError::VaultMismatch);

    let tc_info = ctx.accounts.token_config.to_account_info();
    let base_ata_info = ctx.accounts.token_a_account.to_account_info();
    let wsol_ata_info = ctx.accounts.token_b_account.to_account_info();
    let payer_info = ctx.accounts.caller.to_account_info();
    let ata_prog_info = ctx.accounts.associated_token_program.to_account_info();
    let system_info = ctx.accounts.system_program.to_account_info();
    let ta_prog_info = ctx.accounts.token_a_program.to_account_info();
    let tb_prog_info = ctx.accounts.token_b_program.to_account_info();
    let mint_info = ctx.accounts.mint.to_account_info();
    let wsol_mint_info = ctx.accounts.token_b_mint.to_account_info();

    ensure_ata(
        &ata_prog_info,
        &base_ata_info,
        &tc_info,
        &mint_info,
        &payer_info,
        &system_info,
        &ta_prog_info,
        signer,
    )?;
    ensure_ata(
        &ata_prog_info,
        &wsol_ata_info,
        &tc_info,
        &wsol_mint_info,
        &payer_info,
        &system_info,
        &tb_prog_info,
        signer,
    )?;

    let pre_base = {
        let d = ctx.accounts.token_a_account.try_borrow_data()?;
        let (m, o, a) = read_token(&d)?;
        require_keys_eq!(m, mint_key, FairError::VaultMismatch);
        require_keys_eq!(o, tc_key, FairError::VaultMismatch);
        a
    };
    let pre_wsol = {
        let d = ctx.accounts.token_b_account.try_borrow_data()?;
        let (m, o, a) = read_token(&d)?;
        require_keys_eq!(m, WSOL_MINT, FairError::VaultMismatch);
        require_keys_eq!(o, tc_key, FairError::VaultMismatch);
        a
    };

    // 1. Claim trading fees atomically. Existing WSOL and new fees both go to
    // the 85/10/5 split; only the remove_all_liquidity increment enters 4/3/2/1.
    let pa_info = ctx.accounts.pool_authority.to_account_info();
    let pool_info = ctx.accounts.pool.to_account_info();
    let pos_info = ctx.accounts.position.to_account_info();
    let va_info = ctx.accounts.token_a_vault.to_account_info();
    let vb_info = ctx.accounts.token_b_vault.to_account_info();
    let nft_acc_info = ctx.accounts.position_nft_account.to_account_info();
    let evt_info = ctx.accounts.event_authority.to_account_info();
    let damm_info = ctx.accounts.damm_program.to_account_info();
    let ta_mint_info = ctx.accounts.token_a_mint.to_account_info();
    let tb_mint_info = ctx.accounts.token_b_mint.to_account_info();

    {
        let data = ctx.accounts.allowed_damm.disc_claim_fee.to_vec();
        let ix = rix(
            ctx.accounts.damm_program.key(),
            data,
            vec![
                AccountMeta::new_readonly(pool_authority, false),
                AccountMeta::new_readonly(pool_key, false),
                AccountMeta::new(position_key, false),
                AccountMeta::new(base_ata, false),
                AccountMeta::new(wsol_ata, false),
                AccountMeta::new(ctx.accounts.token_a_vault.key(), false),
                AccountMeta::new(ctx.accounts.token_b_vault.key(), false),
                AccountMeta::new_readonly(mint_key, false),
                AccountMeta::new_readonly(WSOL_MINT, false),
                AccountMeta::new_readonly(nft_acc_info.key(), false),
                AccountMeta::new_readonly(tc_key, true),
                AccountMeta::new_readonly(ctx.accounts.token_a_program.key(), false),
                AccountMeta::new_readonly(ctx.accounts.token_b_program.key(), false),
                AccountMeta::new_readonly(ctx.accounts.event_authority.key(), false),
                AccountMeta::new_readonly(ctx.accounts.damm_program.key(), false),
            ],
        );
        invoke_signed(
            &ix,
            &[
                tc_info.clone(),
                pa_info.clone(),
                pool_info.clone(),
                pos_info.clone(),
                base_ata_info.clone(),
                wsol_ata_info.clone(),
                va_info.clone(),
                vb_info.clone(),
                ta_mint_info.clone(),
                tb_mint_info.clone(),
                nft_acc_info.clone(),
                ta_prog_info.clone(),
                tb_prog_info.clone(),
                evt_info.clone(),
                damm_info.clone(),
            ],
            signer,
        )?;
    }

    let after_fee_base = {
        let d = ctx.accounts.token_a_account.try_borrow_data()?;
        read_token(&d)?.2
    };
    let after_fee_wsol = {
        let d = ctx.accounts.token_b_account.try_borrow_data()?;
        read_token(&d)?.2
    };
    require!(after_fee_base >= pre_base, FairError::MathOverflow);
    require!(after_fee_wsol >= pre_wsol, FairError::MathOverflow);
    let fee_a = after_fee_base - pre_base;
    let fee_b = after_fee_wsol - pre_wsol;

    // 2. Refresh vesting and verify maturity.
    {
        let ix = rix(
            ctx.accounts.damm_program.key(),
            v.disc_refresh_vesting.to_vec(),
            vec![
                AccountMeta::new_readonly(pool_key, false),
                AccountMeta::new(position_key, false),
                AccountMeta::new(nft_acc_info.key(), false),
                AccountMeta::new(tc_key, true),
            ],
        );
        invoke_signed(
            &ix,
            &[
                pool_info.clone(),
                pos_info.clone(),
                nft_acc_info.clone(),
                tc_info.clone(),
                damm_info.clone(),
            ],
            signer,
        )?;
    }
    {
        let data = ctx.accounts.position.try_borrow_data()?;
        require!(
            data.len()
                >= (v.position_unlocked_liq_off as usize)
                    .checked_add(32)
                    .ok_or(FairError::MathOverflow)?
                && data.len()
                    >= (v.position_vested_liq_off as usize)
                        .checked_add(32)
                        .ok_or(FairError::MathOverflow)?
                && data.len()
                    >= (ctx.accounts.allowed_damm.position_locked_liq_off as usize)
                        .checked_add(32)
                        .ok_or(FairError::MathOverflow)?,
            FairError::CurveShapeMismatch
        );
        let vested = u128_at(&data, v.position_vested_liq_off as usize)?;
        let unlocked = u128_at(&data, v.position_unlocked_liq_off as usize)?;
        let permanent =
            u128_at(&data, ctx.accounts.allowed_damm.position_locked_liq_off as usize)?;
        require!(vested == 0, FairError::VestingNotMature);
        require!(permanent == 0, FairError::VestingNotMature);
        require!(unlocked > 0, FairError::VestingNotMature);
    }

    // 3. Claim initialized reward slots, sending all reward tokens to ops_vault.
    let mut remaining_idx = 0usize;
    let mut reward_slots_claimed: u8 = 0;
    let mut total_reward_rent_to_ops: u64 = 0;

    for (i, (initialized, recorded_mint, recorded_vault)) in reward_slots.iter().enumerate() {
        if !*initialized {
            continue;
        }
        require!(
            ctx.remaining_accounts.len() >= remaining_idx + 5,
            FairError::UnexpectedRemainingAccounts
        );
        let reward_vault = &ctx.remaining_accounts[remaining_idx];
        let reward_mint_acc = &ctx.remaining_accounts[remaining_idx + 1];
        let tc_reward_ata = &ctx.remaining_accounts[remaining_idx + 2];
        let ops_reward_ata = &ctx.remaining_accounts[remaining_idx + 3];
        let reward_token_program = &ctx.remaining_accounts[remaining_idx + 4];
        remaining_idx += 5;

        let recorded_mint = *recorded_mint;
        let recorded_vault = *recorded_vault;
        require!(recorded_mint != Pubkey::default(), FairError::RewardMintConflict);
        require_keys_eq!(
            reward_mint_acc.key(),
            recorded_mint,
            FairError::RewardAccountMismatch
        );
        require_keys_eq!(
            reward_vault.key(),
            recorded_vault,
            FairError::RewardAccountMismatch
        );
        require!(
            recorded_mint != mint_key
                && recorded_mint != WSOL_MINT
                && recorded_mint != nft_mint_key,
            FairError::RewardMintConflict
        );

        let reward_program_key = *reward_token_program.key;
        require!(
            reward_program_key == anchor_spl::token::ID
                || reward_program_key == anchor_spl::token_2022::ID,
            FairError::RewardTokenProgramUnsupported
        );
        require_keys_eq!(
            *reward_mint_acc.owner,
            reward_program_key,
            FairError::RewardAccountMismatch
        );
        {
            let md = reward_mint_acc.try_borrow_data()?;
            if reward_program_key == anchor_spl::token_2022::ID {
                // Any Token-2022 mint extension (transfer fee, hook, metadata,
                // etc.) changes the account length; reject until fully verified.
                require!(
                    md.len() == 82,
                    FairError::RewardTokenProgramUnsupported
                );
            } else {
                require!(md.len() >= 82, FairError::InvalidParameter);
            }
        }
        {
            let rd = reward_vault.try_borrow_data()?;
            let (rm, ro, _) = read_token(&rd)?;
            require_keys_eq!(rm, recorded_mint, FairError::RewardAccountMismatch);
            require_keys_eq!(ro, pool_authority, FairError::RewardAccountMismatch);
            require!(
                *reward_vault.owner == reward_program_key,
                FairError::RewardAccountMismatch
            );
        }

        let expected_tc_ata = get_associated_token_address_with_program_id(
            &tc_key,
            &recorded_mint,
            &reward_program_key,
        );
        let expected_ops_ata = get_associated_token_address_with_program_id(
            &ctx.accounts.config.ops_vault,
            &recorded_mint,
            &reward_program_key,
        );
        require_keys_eq!(
            tc_reward_ata.key(),
            expected_tc_ata,
            FairError::RewardAccountMismatch
        );
        require_keys_eq!(
            ops_reward_ata.key(),
            expected_ops_ata,
            FairError::RewardAccountMismatch
        );
        if tc_reward_ata.owner == &anchor_lang::system_program::ID
            || ops_reward_ata.owner == &anchor_lang::system_program::ID
        {
            return Err(FairError::RewardAtaMissing.into());
        }
        let pre_reward = {
            let d = tc_reward_ata.try_borrow_data()?;
            let (m, o, a) = read_token(&d)?;
            require_keys_eq!(m, recorded_mint, FairError::RewardAccountMismatch);
            require_keys_eq!(o, tc_key, FairError::RewardAccountMismatch);
            require!(
                tc_reward_ata.owner == &reward_program_key,
                FairError::RewardAccountMismatch
            );
            a
        };
        {
            let d = ops_reward_ata.try_borrow_data()?;
            let (m, o, _) = read_token(&d)?;
            require_keys_eq!(m, recorded_mint, FairError::RewardAccountMismatch);
            require_keys_eq!(
                o,
                ctx.accounts.config.ops_vault,
                FairError::RewardAccountMismatch
            );
            require!(
                ops_reward_ata.owner == &reward_program_key,
                FairError::RewardAccountMismatch
            );
        }

        // claimReward
        let mut data = Vec::with_capacity(11);
        data.extend_from_slice(&v.disc_claim_reward);
        data.push(i as u8);
        data.push(0u8);
        let ix = rix(
            ctx.accounts.damm_program.key(),
            data,
            vec![
                AccountMeta::new_readonly(pool_authority, false),
                AccountMeta::new(pool_key, false),
                AccountMeta::new(position_key, false),
                AccountMeta::new(reward_vault.key(), false),
                AccountMeta::new_readonly(recorded_mint, false),
                AccountMeta::new(tc_reward_ata.key(), false),
                AccountMeta::new_readonly(nft_acc_info.key(), false),
                AccountMeta::new_readonly(tc_key, true),
                AccountMeta::new_readonly(reward_program_key, false),
                AccountMeta::new_readonly(ctx.accounts.event_authority.key(), false),
                AccountMeta::new_readonly(ctx.accounts.damm_program.key(), false),
            ],
        );
        invoke_signed(
            &ix,
            &[
                pa_info.clone(),
                pool_info.clone(),
                pos_info.clone(),
                reward_vault.clone(),
                reward_mint_acc.clone(),
                tc_reward_ata.clone(),
                nft_acc_info.clone(),
                tc_info.clone(),
                reward_token_program.clone(),
                evt_info.clone(),
                damm_info.clone(),
            ],
            signer,
        )?;

        let after_claim = {
            let d = tc_reward_ata.try_borrow_data()?;
            read_token(&d)?.2
        };
        require!(after_claim >= pre_reward, FairError::MathOverflow);
        let claimed = after_claim - pre_reward;
        let total_to_ops = after_claim;

        if total_to_ops > 0 {
            let md = reward_mint_acc.try_borrow_data()?;
            let decimals = read_mint_decimals(&md)?;
            let mut tdata = Vec::with_capacity(10);
            tdata.push(12u8);
            tdata.extend_from_slice(&total_to_ops.to_le_bytes());
            tdata.push(decimals);
            let ix = rix(
                reward_program_key,
                tdata,
                vec![
                    AccountMeta::new(tc_reward_ata.key(), false),
                    AccountMeta::new_readonly(recorded_mint, false),
                    AccountMeta::new(ops_reward_ata.key(), false),
                    AccountMeta::new_readonly(tc_key, true),
                ],
            );
            invoke_signed(
                &ix,
                &[
                    tc_reward_ata.clone(),
                    reward_mint_acc.clone(),
                    ops_reward_ata.clone(),
                    tc_info.clone(),
                    reward_token_program.clone(),
                ],
                signer,
            )?;
        }

        // Close the temporary ATA into ops_vault; its rent also goes to ops.
        let ops_info = ctx.accounts.ops_vault.to_account_info();
        let before_close = ops_info.lamports();
        close_account_signed(
            reward_token_program,
            tc_reward_ata,
            &ops_info,
            &tc_info,
            signer,
        )?;
        total_reward_rent_to_ops = total_reward_rent_to_ops.saturating_add(
            ops_info.lamports().saturating_sub(before_close),
        );

        emit!(DeadPoolRewardClaimed {
            mint: mint_key,
            reward_mint: recorded_mint,
            pre_existing: pre_reward,
            claimed,
            total_to_ops,
            ops_reward_ata: expected_ops_ata,
            reward_index: i as u8,
        });
        reward_slots_claimed = reward_slots_claimed.saturating_add(1);
    }

    require!(
        remaining_idx == ctx.remaining_accounts.len(),
        FairError::UnexpectedRemainingAccounts
    );

    // 4. Remove all liquidity from the protocol position. Only the WSOL
    // increment from this CPI is LP principal.
    {
        let mut data = Vec::with_capacity(24);
        data.extend_from_slice(&v.disc_remove_all_liquidity);
        data.extend_from_slice(&0u64.to_le_bytes());
        data.extend_from_slice(&0u64.to_le_bytes());
        let ix = rix(
            ctx.accounts.damm_program.key(),
            data,
            vec![
                AccountMeta::new_readonly(pool_authority, false),
                AccountMeta::new(pool_key, false),
                AccountMeta::new(position_key, false),
                AccountMeta::new(base_ata, false),
                AccountMeta::new(wsol_ata, false),
                AccountMeta::new(ctx.accounts.token_a_vault.key(), false),
                AccountMeta::new(ctx.accounts.token_b_vault.key(), false),
                AccountMeta::new_readonly(mint_key, false),
                AccountMeta::new_readonly(WSOL_MINT, false),
                AccountMeta::new_readonly(nft_acc_info.key(), false),
                AccountMeta::new_readonly(tc_key, true),
                AccountMeta::new_readonly(ctx.accounts.token_a_program.key(), false),
                AccountMeta::new_readonly(ctx.accounts.token_b_program.key(), false),
                AccountMeta::new_readonly(ctx.accounts.event_authority.key(), false),
                AccountMeta::new_readonly(ctx.accounts.damm_program.key(), false),
            ],
        );
        invoke_signed(
            &ix,
            &[
                pa_info.clone(),
                pool_info.clone(),
                pos_info.clone(),
                base_ata_info.clone(),
                wsol_ata_info.clone(),
                va_info.clone(),
                vb_info.clone(),
                ta_mint_info.clone(),
                tb_mint_info.clone(),
                nft_acc_info.clone(),
                tc_info.clone(),
                ta_prog_info.clone(),
                tb_prog_info.clone(),
                evt_info.clone(),
                damm_info.clone(),
            ],
            signer,
        )?;
    }

    let after_remove_base = {
        let d = ctx.accounts.token_a_account.try_borrow_data()?;
        read_token(&d)?.2
    };
    let after_remove_wsol = {
        let d = ctx.accounts.token_b_account.try_borrow_data()?;
        read_token(&d)?.2
    };
    require!(after_remove_base >= after_fee_base, FairError::MathOverflow);
    require!(after_remove_wsol >= after_fee_wsol, FairError::MathOverflow);
    let _principal_a = after_remove_base - after_fee_base;
    let principal_b = after_remove_wsol - after_fee_wsol;

    // 5. Burn all base in the token_config ATA (pre-existing + fees + principal).
    if after_remove_base > 0 {
        burn_signed(
            &ta_prog_info,
            &base_ata_info,
            &mint_info,
            &tc_info,
            after_remove_base,
            signer,
        )?;
    }

    // 6. Close WSOL ATA into token_config, then split fee vs principal.
    let pre_close_tc_lamports = tc_info.lamports();
    close_account_signed(
        &tb_prog_info,
        &wsol_ata_info,
        &tc_info,
        &tc_info,
        signer,
    )?;
    let delta = tc_info
        .lamports()
        .checked_sub(pre_close_tc_lamports)
        .ok_or(FairError::MathOverflow)?;
    let total_wsol = after_remove_wsol;
    require!(delta >= total_wsol, FairError::MathOverflow);
    let wsol_rent = delta - total_wsol;

    let fee_total = after_fee_wsol;
    let fee_parts = split_bps(fee_total, &[CHILD_CREATOR_BPS, CHILD_BURN_BPS, CHILD_LIQ_BPS])?;
    let lp_parts = split_bps(
        principal_b,
        &[MOTHER_BURN_BPS, MOTHER_DIVIDEND_BPS, MOTHER_LIQ_BPS, MOTHER_OPS_BPS],
    )?;

    let burn_lamports = fee_parts[1]
        .checked_add(lp_parts[0])
        .ok_or(FairError::MathOverflow)?;
    let liq_lamports = fee_parts[2]
        .checked_add(lp_parts[2])
        .ok_or(FairError::MathOverflow)?;
    let ops_lamports = lp_parts[3]
        .checked_add(wsol_rent)
        .ok_or(FairError::MathOverflow)?;
    let mut rent_to_ops = wsol_rent.saturating_add(total_reward_rent_to_ops);

    // 7. Close base ATA into ops_vault.
    {
        let before = ctx.accounts.ops_vault.lamports();
        close_account_signed(
            &ta_prog_info,
            &base_ata_info,
            &ctx.accounts.ops_vault.to_account_info(),
            &tc_info,
            signer,
        )?;
        rent_to_ops = rent_to_ops.saturating_add(
            ctx.accounts
                .ops_vault
                .lamports()
                .saturating_sub(before),
        );
    }

    // 8. Close position / NFT; rent goes to ops_vault.
    {
        let ops_info = ctx.accounts.ops_vault.to_account_info();
        let before = ops_info.lamports();
        let ix = rix(
            ctx.accounts.damm_program.key(),
            v.disc_close_position.to_vec(),
            vec![
                AccountMeta::new(nft_mint_key, false),
                AccountMeta::new(nft_acc_info.key(), false),
                AccountMeta::new(pool_key, false),
                AccountMeta::new(position_key, false),
                AccountMeta::new_readonly(pool_authority, false),
                AccountMeta::new(ops_info.key(), false),
                AccountMeta::new_readonly(tc_key, true),
                AccountMeta::new_readonly(anchor_spl::token_2022::ID, false),
                AccountMeta::new_readonly(ctx.accounts.event_authority.key(), false),
                AccountMeta::new_readonly(ctx.accounts.damm_program.key(), false),
            ],
        );
        invoke_signed(
            &ix,
            &[
                ctx.accounts.position_nft_mint.to_account_info(),
                nft_acc_info.clone(),
                pool_info.clone(),
                pos_info.clone(),
                pa_info.clone(),
                ops_info.clone(),
                tc_info.clone(),
                ctx.accounts.token_a_program.to_account_info(),
                evt_info.clone(),
                damm_info.clone(),
            ],
            signer,
        )?;
        rent_to_ops = rent_to_ops.saturating_add(ops_info.lamports().saturating_sub(before));
    }

    // 9. Distribute all lamports only after every CPI is finished.
    move_lamports(
        &tc_info,
        &ctx.accounts.creator_recipient.to_account_info(),
        fee_parts[0],
    )?;
    move_lamports(
        &tc_info,
        &ctx.accounts.burn_vault.to_account_info(),
        burn_lamports,
    )?;
    move_lamports(
        &tc_info,
        &ctx.accounts.dividend_vault.to_account_info(),
        lp_parts[1],
    )?;
    move_lamports(
        &tc_info,
        &ctx.accounts.liq_vault.to_account_info(),
        liq_lamports,
    )?;
    move_lamports(&tc_info, &ctx.accounts.ops_vault.to_account_info(), ops_lamports)?;

    let receipt = &mut ctx.accounts.dead_pool_receipt;
    receipt.mint = mint_key;
    receipt.pool = pool_key;
    receipt.position = position_key;
    receipt.caller = ctx.accounts.caller.key();
    receipt.base_burned = after_remove_base;
    receipt.existing_wsol_fee = pre_wsol;
    receipt.new_fee_wsol = fee_b;
    receipt.fee_wsol_total = fee_total;
    receipt.fee_creator_share = fee_parts[0];
    receipt.fee_burn_share = fee_parts[1];
    receipt.fee_liq_share = fee_parts[2];
    receipt.lp_principal_wsol = principal_b;
    receipt.burn_share = lp_parts[0];
    receipt.dividend_share = lp_parts[1];
    receipt.liq_share = lp_parts[2];
    receipt.ops_share = lp_parts[3];
    receipt.rent_to_ops = rent_to_ops;
    receipt.reward_slots_claimed = reward_slots_claimed;
    receipt.at = now;
    receipt.bump = ctx.bumps.dead_pool_receipt;

    emit!(DeadPoolReclaimed {
        mint: mint_key,
        pool: pool_key,
        position: position_key,
        caller: ctx.accounts.caller.key(),
        base_burned: receipt.base_burned,
        fee_wsol_total: receipt.fee_wsol_total,
        lp_principal_wsol: receipt.lp_principal_wsol,
        burn_share: receipt.burn_share,
        dividend_share: receipt.dividend_share,
        liq_share: receipt.liq_share,
        ops_share: receipt.ops_share,
        rent_to_ops: receipt.rent_to_ops,
        reward_slots_claimed: receipt.reward_slots_claimed,
        fee_a,
    });
    Ok(())
}

#[event]
pub struct DeadPoolQualified {
    pub mint: Pubkey,
    pub pool: Pubkey,
    pub streak_start: i64,
    pub qualified_at: i64,
    pub ratio_bps: u16,
}

#[event]
pub struct DeadPoolStreakUpdated {
    pub mint: Pubkey,
    pub pool: Pubkey,
    pub streak_start: i64,
    pub last_checkpoint: i64,
    pub ratio_bps: u16,
}

#[event]
pub struct DeadPoolStreakReset {
    pub mint: Pubkey,
    pub pool: Pubkey,
    pub ratio_bps: u16,
}

#[event]
pub struct DeadPoolAnnounced {
    pub mint: Pubkey,
    pub pool: Pubkey,
    pub qualified_at: i64,
    pub announced_at: i64,
    pub announced_by: Pubkey,
}

#[event]
pub struct DeadPoolRewardClaimed {
    pub mint: Pubkey,
    pub reward_mint: Pubkey,
    pub pre_existing: u64,
    pub claimed: u64,
    pub total_to_ops: u64,
    pub ops_reward_ata: Pubkey,
    pub reward_index: u8,
}

#[event]
pub struct DeadPoolReclaimed {
    pub mint: Pubkey,
    pub pool: Pubkey,
    pub position: Pubkey,
    pub caller: Pubkey,
    pub base_burned: u64,
    pub fee_wsol_total: u64,
    pub lp_principal_wsol: u64,
    pub burn_share: u64,
    pub dividend_share: u64,
    pub liq_share: u64,
    pub ops_share: u64,
    pub rent_to_ops: u64,
    pub reward_slots_claimed: u8,
    pub fee_a: u64,
}
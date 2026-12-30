//! FAIR platform core program (world 6).
//!
//! Design basis: the design checklist document. Hard rules: apart from WSOL_MINT and our own vaults and PDAs, no external address literal appears in the program; mother and child tokens are 1,000,000,000 each, minted in one go by the curve program inside its pool-creation instruction, and this program only recognizes the mint without minting; tax rates, split ratios and reserve ratios are all hardcoded with no setter; external programs (DBC, DAMM, third-party exits) are always introduced through whitelist accounts and only the whitelist is read at runtime.





use anchor_lang::prelude::*;

declare_id!("fairMPLfy3SzF2zXoM326YFg4K4dku3b79Nq44JJd7f");

pub mod constants;
pub mod errors;
pub mod instructions;
pub mod state;
pub mod utils;

use instructions::*;
use state::ExitMode;

#[program]
pub mod fair_core {
    use super::*;

    // ---------- administration ----------
    pub fn initialize_config(ctx: Context<InitializeConfig>, args: InitConfigArgs) -> Result<()> {
        instructions::admin::initialize_config(ctx, args)
    }

    pub fn propose_admin(ctx: Context<AdminOnly>, new_admin: Pubkey) -> Result<()> {
        instructions::admin::propose_admin(ctx, new_admin)
    }

    pub fn accept_admin(ctx: Context<AcceptAdmin>) -> Result<()> {
        instructions::admin::accept_admin(ctx)
    }

    pub fn set_dividend_authority(
        ctx: Context<AdminOnly>,
        new_authority: Pubkey,
    ) -> Result<()> {
        instructions::admin::set_dividend_authority(ctx, new_authority)
    }

    pub fn set_ops_owner(ctx: Context<AdminOnly>, new_owner: Pubkey) -> Result<()> {
        instructions::admin::set_ops_owner(ctx, new_owner)
    }

    pub fn set_paused(ctx: Context<AdminOnly>, paused: bool) -> Result<()> {
        instructions::admin::set_paused(ctx, paused)
    }

    pub fn set_ops(ctx: Context<AdminOnly>, new_ops: Pubkey) -> Result<()> {
        instructions::admin::set_ops(ctx, new_ops)
    }

    // ---------- minting ----------
    pub fn precommit_mother_mint(ctx: Context<PrecommitMotherMint>) -> Result<()> {
        instructions::mint::precommit_mother_mint(ctx)
    }

    pub fn create_mother_mint(ctx: Context<CreateMotherMint>, meta: TokenMeta) -> Result<()> {
        instructions::mint::create_mother_mint(ctx, meta)
    }

    pub fn create_child_token(
        ctx: Context<CreateChildToken>,
        meta: TokenMeta,
        exit_mode: ExitMode,
        exit_program: Pubkey,
        exit_data_hash: [u8; 32],
    ) -> Result<()> {
        instructions::mint::create_child_token(ctx, meta, exit_mode, exit_program, exit_data_hash)
    }

    /// Compact registration. Same accounts and same economics as `create_child_token`; only the
    /// metadata encoding differs, which is what keeps a launch inside one transaction.
    pub fn create_child_token_v2(
        ctx: Context<CreateChildToken>,
        meta: ChildMeta,
        exit_mode: ExitMode,
        exit_program: Pubkey,
        exit_data_hash: [u8; 32],
    ) -> Result<()> {
        instructions::mint::create_child_token_v2(ctx, meta, exit_mode, exit_program, exit_data_hash)
    }

    /// Registration that reads name/symbol/uri from the child mint's Token-2022 metadata,
    /// which the curve program wrote in this same transaction, and takes the exit payload as
    /// optional because only the External exit carries one. Accounts, economics and the stored
    /// `TokenConfig` are identical to `create_child_token_v2`.
    pub fn create_child_token_v3(
        ctx: Context<CreateChildToken>,
        exit_mode: ExitMode,
        exit_program: Option<Pubkey>,
        exit_data_hash: Option<[u8; 32]>,
    ) -> Result<()> {
        instructions::mint_v3::create_child_token_v3(ctx, exit_mode, exit_program, exit_data_hash)
    }

    // ---------- one-shot relaunch lifecycle ----------
    pub fn retire_old_mother_and_relaunch(
        ctx: Context<RetireOldMotherAndRelaunch>,
        new_mother_mint: Pubkey,
        new_dbc_config: Pubkey,
        zero_holder_report_hash: [u8; 32],
        zero_holder_slot: u64,
    ) -> Result<()> {
        instructions::relaunch::retire_old_mother_and_relaunch(
            ctx,
            new_mother_mint,
            new_dbc_config,
            zero_holder_report_hash,
            zero_holder_slot,
        )
    }

    pub fn retire_token(ctx: Context<RetireToken>, mint: Pubkey) -> Result<()> {
        instructions::relaunch::retire_token(ctx, mint)
    }

    pub fn drain_legacy_vaults(ctx: Context<DrainLegacyVaults>) -> Result<()> {
        instructions::relaunch::drain_legacy_vaults(ctx)
    }

    // ---------- whitelist ----------
    pub fn allow_curve(ctx: Context<AllowCurve>, args: AllowCurveArgs) -> Result<()> {
        instructions::whitelist::allow_curve(ctx, args)
    }

    pub fn set_curve_active(ctx: Context<ToggleCurve>, active: bool) -> Result<()> {
        instructions::whitelist::set_curve_active(ctx, active)
    }

    pub fn allow_damm(ctx: Context<AllowDamm>, args: AllowDammArgs) -> Result<()> {
        instructions::whitelist::allow_damm(ctx, args)
    }

    pub fn allow_damm_vesting(
        ctx: Context<AllowDammVesting>,
        args: AllowDammVestingArgs,
    ) -> Result<()> {
        instructions::whitelist::allow_damm_vesting(ctx, args)
    }

    pub fn set_damm_vesting_flags(
        ctx: Context<ToggleDammVesting>,
        active: bool,
        reclaim_active: bool,
    ) -> Result<()> {
        instructions::whitelist::set_damm_vesting_flags(ctx, active, reclaim_active)
    }

    pub fn set_damm_active(ctx: Context<ToggleDamm>, active: bool) -> Result<()> {
        instructions::whitelist::set_damm_active(ctx, active)
    }

    /// External exit registration: one record per recipient address, with the PDA derived from the address.
    pub fn allow_exit(ctx: Context<AllowExit>, args: AllowExitArgs) -> Result<()> {
        instructions::whitelist::allow_exit(ctx, args)
    }

    pub fn set_exit_active(ctx: Context<ToggleExit>, active: bool) -> Result<()> {
        instructions::whitelist::set_exit_active(ctx, active)
    }

    // ---------- fee split ---------- / Withdraw the creator's 80% of curve fees into TokenConfig, then split. Without this the curve-phase money would sit in the pool forever, since the creator is a TokenConfig PDA and only this program can sign for it.


    pub fn claim_curve_fees(ctx: Context<ClaimCurveFees>) -> Result<()> {
        instructions::fees::claim_curve_fees(ctx)
    }

    pub fn split_mother_fees(ctx: Context<SplitMotherFees>) -> Result<()> {
        instructions::fees::split_mother_fees(ctx)
    }

    pub fn split_child_fees(ctx: Context<SplitChildFees>) -> Result<()> {
        instructions::fees::split_child_fees(ctx)
    }

    // ---------- vaults ----------
    pub fn harvest_dev_vesting(ctx: Context<HarvestDevVesting>) -> Result<()> {
        instructions::vaults::harvest_dev_vesting(ctx)
    }

    pub fn sweep_ops_vault(ctx: Context<SweepOpsVault>) -> Result<()> {
        instructions::vaults::sweep_ops_vault(ctx)
    }

    // ---------- dividends ----------
    pub fn create_dividend_round(
        ctx: Context<CreateDividendRound>,
        round_id: u64,
        root: [u8; 32],
        total: u64,
        snapshot_slot: u64,
    ) -> Result<()> {
        instructions::dividend::create_dividend_round(ctx, round_id, root, total, snapshot_slot)
    }

    pub fn claim_dividend(
        ctx: Context<ClaimDividend>,
        round_id: u64,
        amount: u64,
        proof: Vec<[u8; 32]>,
    ) -> Result<()> {
        instructions::dividend::claim_dividend(ctx, round_id, amount, proof)
    }

    pub fn close_round(ctx: Context<CloseRound>, round_id: u64) -> Result<()> {
        instructions::dividend::close_round(ctx, round_id)
    }

    // ---------- curve and migration ----------
    pub fn bind_pool(ctx: Context<BindPool>) -> Result<()> {
        instructions::curve::bind_pool(ctx)
    }

    pub fn bind_pool_vesting(ctx: Context<BindPoolVesting>) -> Result<()> {
        instructions::curve::bind_pool_vesting(ctx)
    }

    pub fn check_dead_pool(ctx: Context<CheckDeadPool>) -> Result<()> {
        instructions::dead_pool::check_dead_pool(ctx)
    }

    pub fn announce_dead_pool(ctx: Context<AnnounceDeadPool>) -> Result<()> {
        instructions::dead_pool::announce_dead_pool(ctx)
    }

    pub fn reclaim_dead_pool<'info>(
        ctx: Context<'_, '_, '_, 'info, ReclaimDeadPool<'info>>,
    ) -> Result<()> {
        instructions::dead_pool::reclaim_dead_pool(ctx)
    }

    // ---------- hand-rolled AMM instructions ----------
    pub fn burn_buyback(ctx: Context<BurnBuyback>, min_fair_out: u64) -> Result<()> {
        instructions::exec::burn_buyback(ctx, min_fair_out)
    }

    pub fn add_liquidity_vault(
        ctx: Context<AddLiquidityVault>,
        sol_amount: u64,
        liquidity_delta: u128,
        token_a_max: u64,
        token_b_max: u64,
        min_fair_out: u64,
    ) -> Result<()> {
        instructions::exec::add_liquidity_vault(
            ctx,
            sol_amount,
            liquidity_delta,
            token_a_max,
            token_b_max,
            min_fair_out,
        )
    }

    pub fn claim_pool_fee(ctx: Context<ClaimPoolFee>) -> Result<()> {
        instructions::exec::claim_pool_fee(ctx)
    }
}

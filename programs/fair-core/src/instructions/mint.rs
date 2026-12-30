use anchor_lang::prelude::*;
use anchor_lang::AccountDeserialize;
use anchor_spl::associated_token::AssociatedToken;
use anchor_spl::token_interface::{Mint, TokenAccount, TokenInterface};

use crate::constants::*;
use crate::errors::FairError;
use crate::instructions::curve::verify_curve_pool;
use crate::state::{
    AllowedCurve, Config, ExitMode, LaunchReceipt, MotherRelaunchReceipt, TokenConfig,
};
use crate::utils::{pubkey_at, u64_at};

#[derive(AnchorSerialize, AnchorDeserialize, Clone)]
pub struct TokenMeta {
    pub name: [u8; 32],
    pub symbol: [u8; 10],
    pub uri: [u8; 200],
}

/// Metadata limits enforced by the compact entry only. They are byte counts, not character
/// counts, so a multi-byte name can reach the limit sooner than the character count suggests.
pub const CHILD_NAME_MAX: usize = 32;
pub const CHILD_SYMBOL_MAX: usize = 10;
/// The official short link is 46 bytes (20 hex characters); 48 leaves room for a longer id.
pub const CHILD_URI_MAX: usize = 48;

/// Variable-length metadata accepted by `create_child_token_v2`. Encoding three strings
/// instead of the fixed-size `TokenMeta` arrays removes roughly 220 bytes of instruction
/// data, which is what makes a single-transaction launch fit inside the 1232-byte limit.
#[derive(AnchorSerialize, AnchorDeserialize, Clone)]
pub struct ChildMeta {
    pub name: String,
    pub symbol: String,
    pub uri: String,
}

/// If an exit account's owner is a token program it is an ordinary token account that its authority can close and take the rent for, so the promised 85% destination can vanish at any time and is always rejected.

pub(crate) fn token_like_owner(owner: &Pubkey) -> bool {
    *owner == anchor_spl::token::ID || *owner == anchor_spl::token_2022::ID
}

/// Upgrade loaders (BPFLoaderUpgradeable, BPFLoader2, BPFLoader) hold reclaimable accounts such as ProgramData, whose balance the upgrade authority can move out, so they cannot serve as an exit destination either.

pub(crate) fn loader_owned(owner: &Pubkey) -> bool {
    use anchor_lang::solana_program::bpf_loader;
    use anchor_lang::solana_program::bpf_loader_deprecated;
    use anchor_lang::solana_program::bpf_loader_upgradeable;
    *owner == bpf_loader_upgradeable::ID
        || *owner == bpf_loader::ID
        || *owner == bpf_loader_deprecated::ID
}

/// Register a token that already exists. The mint is created and fully minted by the curve program inside its own pool-creation instruction, so this program does not create the mint, mint tokens or renounce authorities; the curve program already did all of that. Three things happen here: prove the mint is the base mint of an existing pool under one of our whitelisted tables, prove it is fully minted with mint and freeze authorities renounced, and write TokenConfig plus the launch receipt. Which table and pool to use is specified by the caller in the accounts and checked against the whitelist, so switching pools or tables never needs a bytecode change.





fn verify_curve_backed_mint<'info>(
    a: &AllowedCurve,
    dbc_program: &UncheckedAccount<'info>,
    dbc_config: &UncheckedAccount<'info>,
    dbc_pool: &UncheckedAccount<'info>,
    mint: &InterfaceAccount<'info, Mint>,
    is_mother: bool,
) -> Result<(u64, Pubkey)> {
    require!(a.active, FairError::CurveNotAllowed);
    require_keys_eq!(dbc_program.key(), a.dbc_program, FairError::DbcProgramMismatch);
    require_keys_eq!(dbc_config.key(), a.dbc_config, FairError::DbcConfigMismatch);
    require!(dbc_program.executable, FairError::DbcProgramMismatch);
    require!(dbc_pool.owner == &a.dbc_program, FairError::CurveOwnerMismatch);

    // The mint itself must be fully minted, with mint and freeze authorities no longer held by anyone.
    require_eq!(mint.decimals, TOKEN_DECIMALS, FairError::SupplyMismatch);
    require_eq!(mint.supply, TOKEN_TOTAL_SUPPLY, FairError::SupplyMismatch);
    require!(mint.mint_authority.is_none(), FairError::MintNotImmutable);
    require!(mint.freeze_authority.is_none(), FairError::MintNotImmutable);

    let cfg_data = dbc_config.try_borrow_data()?;
    let pool_data = dbc_pool.try_borrow_data()?;
    verify_curve_pool(
        a,
        &dbc_config.key(),
        &cfg_data,
        &dbc_pool.key(),
        &pool_data,
        &mint.key(),
        is_mother,
    )?;

    let quote_reserve = if a.pool_quote_reserve_off > 0 {
        u64_at(&pool_data, a.pool_quote_reserve_off as usize)?
    } else {
        0
    };
    let creator = if a.pool_creator_off > 0 {
        pubkey_at(&pool_data, a.pool_creator_off as usize)?
    } else {
        Pubkey::default()
    };
    Ok((quote_reserve, creator))
}

// ---------------------------------------------------------------- mother token

/// Precommit the future mother mint so children can launch first. The actual
/// mother registration still goes through `create_mother_mint`, which must use
/// this exact mint.
#[derive(Accounts)]
pub struct PrecommitMotherMint<'info> {
    #[account(mut)]
    pub admin: Signer<'info>,

    #[account(
        mut,
        seeds = [CONFIG_SEED],
        bump = config.bump,
        has_one = admin @ FairError::Unauthorized
    )]
    pub config: Account<'info, Config>,

    /// CHECK: planned mother mint address; must not already be an initialized mint
    pub planned_mother_mint: UncheckedAccount<'info>,

    /// Planned TokenConfig PDA, initialized as an empty placeholder so nobody
    /// can grief its later create_mother_mint `init` with a 1-lamport transfer.
    #[account(
        init,
        payer = admin,
        space = 8 + TokenConfig::INIT_SPACE,
        seeds = [TOKEN_CONFIG_SEED, planned_mother_mint.key().as_ref()],
        bump
    )]
    pub planned_token_config: Account<'info, TokenConfig>,

    /// Planned LaunchReceipt PDA, initialized as an empty placeholder for the
    /// same reason; create_mother_mint fills it in later.
    #[account(
        init,
        payer = admin,
        space = 8 + LaunchReceipt::INIT_SPACE,
        seeds = [LAUNCH_RECEIPT_SEED, planned_mother_mint.key().as_ref()],
        bump
    )]
    pub planned_launch_receipt: Account<'info, LaunchReceipt>,

    /// CHECK: planned RetiredToken PDA; must be empty before precommit
    #[account(seeds = [RETIRED_TOKEN_SEED, planned_mother_mint.key().as_ref()], bump)]
    pub planned_retired_token: UncheckedAccount<'info>,

    /// CHECK: singleton relaunch receipt PDA; when present its pinned mint must match
    #[account(seeds = [MOTHER_RELAUNCH_RECEIPT_SEED], bump)]
    pub mother_relaunch_receipt: UncheckedAccount<'info>,

    pub system_program: Program<'info, System>,
}

pub fn precommit_mother_mint(ctx: Context<PrecommitMotherMint>) -> Result<()> {
    let config = &mut ctx.accounts.config;
    require!(
        config.mother_mint == Pubkey::default(),
        FairError::MotherMintAlreadyPrecommitted
    );

    let planned_key = ctx.accounts.planned_mother_mint.key();
    require!(planned_key != Pubkey::default(), FairError::InvalidParameter);

    let system_id = anchor_lang::system_program::ID;
    let mint_ai = ctx.accounts.planned_mother_mint.to_account_info();
    require!(
        mint_ai.owner == &system_id && mint_ai.data_is_empty() && !mint_ai.executable,
        FairError::PlannedMotherMintExists
    );

    for ai in [ctx.accounts.planned_retired_token.to_account_info()] {
        require!(
            ai.owner == &system_id && ai.data_is_empty() && !ai.executable,
            FairError::PrecommitAccountOccupied
        );
    }

    let receipt_ai = ctx.accounts.mother_relaunch_receipt.to_account_info();
    if receipt_ai.owner == &crate::ID {
        let data = receipt_ai.try_borrow_data()?;
        let mut slice: &[u8] = &data;
        let receipt = MotherRelaunchReceipt::try_deserialize(&mut slice)?;
        require_eq!(
            receipt.bump,
            ctx.bumps.mother_relaunch_receipt,
            FairError::InvalidReceipt
        );
        require_keys_eq!(
            receipt.new_mother_mint,
            planned_key,
            FairError::ReceiptMismatch
        );
    } else {
        require!(
            receipt_ai.owner == &system_id && receipt_ai.data_is_empty(),
            FairError::InvalidReceipt
        );
    }

    config.mother_mint = planned_key;
    emit!(MotherMintPrecommitted { mint: planned_key });
    Ok(())
}

#[derive(Accounts)]
pub struct CreateMotherMint<'info> {
    #[account(mut)]
    pub admin: Signer<'info>,

    #[account(
        mut,
        seeds = [CONFIG_SEED],
        bump = config.bump,
        has_one = admin @ FairError::Unauthorized
    )]
    pub config: Account<'info, Config>,

    /// The mother mint whose pool the curve program already built and fully minted. Recognized here only; nothing is created or minted.
    #[account(mint::token_program = token_program)]
    pub mother_mint: InterfaceAccount<'info, Mint>,

    #[account(
        seeds = [ALLOWED_CURVE_SEED, dbc_program.key().as_ref(), dbc_config.key().as_ref()],
        bump = allowed_curve.bump
    )]
    pub allowed_curve: Account<'info, AllowedCurve>,

    /// CHECK: curve program, compared against the whitelist only
    pub dbc_program: UncheckedAccount<'info>,

    /// CHECK: curve config table, compared against the whitelist and read only
    pub dbc_config: UncheckedAccount<'info>,

    /// CHECK: the curve pool built in this launch
    pub dbc_pool: UncheckedAccount<'info>,

    /// CHECK: destination of the 5%, a derived PDA whose ATA receives the leftover from the curve program
    #[account(seeds = [DEV_VAULT_SEED], bump)]
    pub dev_vault: UncheckedAccount<'info>,

    /// Where the 50,000,000 actually land: the ATA owned by dev_vault, created here in passing.
    ///
    /// This must be init_if_needed: the ATA address is publicly derivable from (mint, dev_vault), so anyone can pay one rent and create it in advance, and a non-idempotent init would then make the mother token impossible to launch, a permanent DoS. Idempotent re-creation still enforces mint, authority and token_program through the associated_token constraint.


    #[account(
        init_if_needed,
        payer = admin,
        associated_token::mint = mother_mint,
        associated_token::authority = dev_vault,
        associated_token::token_program = token_program
    )]
    pub dev_vault_ata: InterfaceAccount<'info, TokenAccount>,

    #[account(
        init_if_needed,
        payer = admin,
        space = 8 + TokenConfig::INIT_SPACE,
        seeds = [TOKEN_CONFIG_SEED, mother_mint.key().as_ref()],
        bump
    )]
    pub token_config: Account<'info, TokenConfig>,

    #[account(
        init_if_needed,
        payer = admin,
        space = 8 + LaunchReceipt::INIT_SPACE,
        seeds = [LAUNCH_RECEIPT_SEED, mother_mint.key().as_ref()],
        bump
    )]
    pub launch_receipt: Account<'info, LaunchReceipt>,

    /// CHECK: singleton relaunch receipt PDA. It is empty before any relaunch and is
    /// initialized once by retire_old_mother_and_relaunch; when present, its pinned
    /// new_mother_mint/new_dbc_config are enforced by the handler.
    #[account(seeds = [MOTHER_RELAUNCH_RECEIPT_SEED], bump)]
    pub mother_relaunch_receipt: UncheckedAccount<'info>,

    pub token_program: Interface<'info, TokenInterface>,
    pub associated_token_program: Program<'info, AssociatedToken>,
    pub system_program: Program<'info, System>,
}

pub fn create_mother_mint(ctx: Context<CreateMotherMint>, meta: TokenMeta) -> Result<()> {
    let planned = ctx.accounts.config.mother_mint;
    if planned != Pubkey::default() {
        require_keys_eq!(
            ctx.accounts.mother_mint.key(),
            planned,
            FairError::MotherMintMismatch
        );
    }

    // After the one-shot relaunch receipt exists, the next mother is permanently pinned to
    // receipt.new_mother_mint and receipt.new_dbc_config. Before the first launch the PDA is
    // empty and the legacy first-launch path remains available. While paused, only the
    // receipt-anchored post-reset registration is allowed; this is required because reset
    // itself must run paused and continues through create_mother_mint before any unpause.
    let receipt_ai = ctx.accounts.mother_relaunch_receipt.to_account_info();
    if receipt_ai.owner == &crate::ID {
        let data = receipt_ai.try_borrow_data()?;
        let mut slice: &[u8] = &data;
        let receipt = MotherRelaunchReceipt::try_deserialize(&mut slice)?;
        require_eq!(
            receipt.bump,
            ctx.bumps.mother_relaunch_receipt,
            FairError::InvalidReceipt
        );
        require_keys_eq!(
            ctx.accounts.mother_mint.key(),
            receipt.new_mother_mint,
            FairError::ReceiptMismatch
        );
        require_keys_eq!(
            ctx.accounts.dbc_config.key(),
            receipt.new_dbc_config,
            FairError::ReceiptMismatch
        );
    } else {
        require!(
            receipt_ai.owner == &anchor_lang::system_program::ID && receipt_ai.data_is_empty(),
            FairError::InvalidReceipt
        );
        require!(!ctx.accounts.config.paused, FairError::Paused);
    }
    require_keys_eq!(
        ctx.accounts.dev_vault.key(),
        ctx.accounts.config.dev_vault,
        FairError::VaultMismatch
    );

    let (quote_reserve, pool_creator) = verify_curve_backed_mint(
        &ctx.accounts.allowed_curve,
        &ctx.accounts.dbc_program,
        &ctx.accounts.dbc_config,
        &ctx.accounts.dbc_pool,
        &ctx.accounts.mother_mint,
        true,
    )?;

    // The pool creator must be this program's config PDA: the curve program's 80% only accepts the creator's signature, so a keeper that left the creator as itself would make the money unreachable for the protocol forever. Failing here rejects the registration.

    require!(
        ctx.accounts.allowed_curve.pool_creator_off >= 8,
        FairError::InvalidParameter
    );
    require_keys_eq!(
        pool_creator,
        ctx.accounts.config.key(),
        FairError::CurveShapeMismatch
    );

    // If the whitelist registered a leftover offset, check it on the spot: the 5% may only land in our dev_vault, and any other address fails immediately, so the error appears before launch instead of after 100 SOL of trading.

    if ctx.accounts.allowed_curve.cfg_leftover_off > 0 {
        let cfg_data = ctx.accounts.dbc_config.try_borrow_data()?;
        let leftover = pubkey_at(
            &cfg_data,
            ctx.accounts.allowed_curve.cfg_leftover_off as usize,
        )?;
        require_keys_eq!(
            leftover,
            ctx.accounts.dev_vault.key(),
            FairError::LeftoverReceiverMismatch
        );
    }

    require!(
        ctx.accounts.token_config.mint == Pubkey::default()
            && ctx.accounts.token_config.creator == Pubkey::default()
            && !ctx.accounts.token_config.is_mother,
        FairError::PrecommitAccountOccupied
    );
    require!(
        ctx.accounts.launch_receipt.mint == Pubkey::default()
            && ctx.accounts.launch_receipt.mother_mint == Pubkey::default()
            && !ctx.accounts.launch_receipt.is_mother,
        FairError::PrecommitAccountOccupied
    );

    let now = Clock::get()?.unix_timestamp;
    let mint_key = ctx.accounts.mother_mint.key();

    let tc = &mut ctx.accounts.token_config;
    tc.mint = mint_key;
    tc.creator = ctx.accounts.admin.key();
    tc.is_mother = true;
    tc.name = meta.name;
    tc.symbol = meta.symbol;
    tc.uri = meta.uri;
    tc.exit_mode = ExitMode::Creator;
    tc.exit_program = Pubkey::default();
    tc.exit_data_hash = [0u8; 32];
    tc.curve_pool = ctx.accounts.dbc_pool.key();
    tc.curve_config = ctx.accounts.dbc_config.key();
    tc.pool = Pubkey::default();
    tc.position = Pubkey::default();
    tc.position_nft = Pubkey::default();
    tc.init_at = now;
    tc.migrated = false;
    tc.bump = ctx.bumps.token_config;

    let receipt = &mut ctx.accounts.launch_receipt;
    receipt.mint = mint_key;
    receipt.mother_mint = mint_key;
    receipt.pool = ctx.accounts.dbc_pool.key();
    // The on-chain creator follows what the pool records, falling back to the signer when the table has no such offset. The receipt records a person: the pool creator is already pinned to this program's PDA and no longer useful for attribution.

    receipt.creator = ctx.accounts.admin.key();
    receipt.is_mother = true;
    receipt.raised_lamports = quote_reserve;
    receipt.at_slot = Clock::get()?.slot;
    receipt.at_time = now;
    receipt.bump = ctx.bumps.launch_receipt;

    let config = &mut ctx.accounts.config;
    config.mother_mint = mint_key;
    config.token_count = config.token_count.saturating_add(1);
    // The vesting clock does not start here; it waits until migration completes and the leftover is actually withdrawn into dev_vault (bind_pool).

    emit!(LaunchRecorded {
        mint: mint_key,
        pool: ctx.accounts.dbc_pool.key(),
        is_mother: true,
        raised_lamports: quote_reserve,
    });
    Ok(())
}

// ---------------------------------------------------------------- child token

#[derive(Accounts)]
pub struct CreateChildToken<'info> {
    #[account(mut)]
    pub creator: Signer<'info>,

    #[account(mut, seeds = [CONFIG_SEED], bump = config.bump)]
    pub config: Account<'info, Config>,

    /// The child mint whose pool the curve program already built and fully minted. Recognized here only. The signer is the anti-front-running guard: the registrant must hold this mint's key, see the note in the handler.

    #[account(
        signer,
        mint::token_program = token_program,
        constraint = child_mint.key() != config.mother_mint @ FairError::MotherMintCannotBeChild
    )]
    pub child_mint: InterfaceAccount<'info, Mint>,

    #[account(
        seeds = [ALLOWED_CURVE_SEED, dbc_program.key().as_ref(), dbc_config.key().as_ref()],
        bump = allowed_curve.bump
    )]
    pub allowed_curve: Account<'info, AllowedCurve>,

    /// CHECK: curve program, compared against the whitelist only
    pub dbc_program: UncheckedAccount<'info>,

    /// CHECK: curve config table, compared against the whitelist and read only
    pub dbc_config: UncheckedAccount<'info>,

    /// CHECK: the curve pool built in this launch
    pub dbc_pool: UncheckedAccount<'info>,

    #[account(
        init,
        payer = creator,
        space = 8 + TokenConfig::INIT_SPACE,
        seeds = [TOKEN_CONFIG_SEED, child_mint.key().as_ref()],
        bump
    )]
    pub token_config: Account<'info, TokenConfig>,

    #[account(
        init,
        payer = creator,
        space = 8 + LaunchReceipt::INIT_SPACE,
        seeds = [LAUNCH_RECEIPT_SEED, child_mint.key().as_ref()],
        bump
    )]
    pub launch_receipt: Account<'info, LaunchReceipt>,

    /// CHECK: operations vault, destination of the 0.01 SOL launch fee, with the address fixed by config
    #[account(mut, address = config.ops_vault @ FairError::VaultMismatch)]
    pub ops_vault: UncheckedAccount<'info>,

    pub token_program: Interface<'info, TokenInterface>,
    pub system_program: Program<'info, System>,
}

/// Shared gate for every child entry (legacy, v2 and v3): a precommitted
/// mother mint may never be registered as a child, and every child mint must
/// carry the VAUL base58 suffix.
pub(crate) fn verify_child_mint(config: &Config, child_mint: &Pubkey) -> Result<()> {
    require_keys_neq!(
        *child_mint,
        config.mother_mint,
        FairError::MotherMintCannotBeChild
    );
    require!(
        crate::utils::mint_has_vaul_suffix(child_mint),
        FairError::ChildMintSuffixInvalid
    );
    Ok(())
}

/// Legacy entry. It takes the fixed-size `TokenMeta` exactly as before and hands it straight to
/// the shared implementation: no validation, no conversion, so historical inputs (a URI of up
/// to 200 bytes, arbitrary fixed-size bytes) keep behaving exactly as they did.
pub fn create_child_token(
    ctx: Context<CreateChildToken>,
    meta: TokenMeta,
    exit_mode: ExitMode,
    exit_program: Pubkey,
    exit_data_hash: [u8; 32],
) -> Result<()> {
    create_child_token_impl(ctx, meta, exit_mode, exit_program, exit_data_hash)
}

/// Compact entry. It validates the variable-length metadata and pads it into `TokenMeta`
/// before handing over to the same implementation. The new limits live only here, so the
/// legacy path can never be affected by them.
pub fn create_child_token_v2(
    ctx: Context<CreateChildToken>,
    meta: ChildMeta,
    exit_mode: ExitMode,
    exit_program: Pubkey,
    exit_data_hash: [u8; 32],
) -> Result<()> {
    verify_child_mint(&ctx.accounts.config, &ctx.accounts.child_mint.key())?;
    let name = meta.name.as_bytes();
    let symbol = meta.symbol.as_bytes();
    let uri = meta.uri.as_bytes();
    require!(name.len() <= CHILD_NAME_MAX, FairError::MetadataNameTooLong);
    require!(symbol.len() <= CHILD_SYMBOL_MAX, FairError::MetadataSymbolTooLong);
    require!(uri.len() <= CHILD_URI_MAX, FairError::MetadataUriTooLong);

    // Zero-padded conversion, byte for byte the same layout the legacy entry would receive.
    let mut fixed = TokenMeta {
        name: [0u8; 32],
        symbol: [0u8; 10],
        uri: [0u8; 200],
    };
    fixed.name[..name.len()].copy_from_slice(name);
    fixed.symbol[..symbol.len()].copy_from_slice(symbol);
    fixed.uri[..uri.len()].copy_from_slice(uri);

    create_child_token_impl(ctx, fixed, exit_mode, exit_program, exit_data_hash)
}

/// Shared implementation used by both entries. The account layout, the anti-front-running
/// guard, curve verification, the 0.01 SOL fee and every write below are unchanged.
pub(crate) fn create_child_token_impl(
    ctx: Context<CreateChildToken>,
    meta: TokenMeta,
    exit_mode: ExitMode,
    exit_program: Pubkey,
    exit_data_hash: [u8; 32],
) -> Result<()> {
    require!(!ctx.accounts.config.paused, FairError::Paused);
    verify_child_mint(&ctx.accounts.config, &ctx.accounts.child_mint.key())?;
    // Anti-front-running guard: the registering signer must be the pool creator. After the pool is built the creator has been transferred to the token_config PDA, whose address is publicly derivable, so comparing pool_creator against that PDA alone would let anyone who sees the pool call this instruction first, write themselves into tc.creator, and later collect this token's 85%. Only the creator holds the mint key, generated locally before pool creation and revealed at creation, so child_mint itself must sign; without the private key nobody can write the creator. The signer constraint is already in the account struct and is asserted again here in case it is removed later.





    require!(
        ctx.accounts.child_mint.to_account_info().is_signer,
        FairError::NotPoolCreator
    );
    // Children only require the mother to be minted, not its curve to have finished migrating: children can launch before the mother's pool is up, otherwise a mother stuck on the curve would block every child launch on the platform.

    require!(
        ctx.accounts.config.mother_mint != Pubkey::default(),
        FairError::MotherMintMissing
    );

    // All three exits are enabled (Creator 0, MotherLiquidity 1, External 2).
    // External follows the whitepaper rule: the creator names any account held by a program
    // (not a plain System-owned wallet); the program only transfers the 85% directly and never
    // calls that program, so an external failure cannot roll back the split. No admin
    // registration is required.
    match exit_mode {
        ExitMode::External => {
            require!(exit_program != Pubkey::default(), FairError::InvalidExitMode);
            // The destination is the account named by exit_program. Clients pass it in
            // remaining_accounts; older clients also pass an allowed_exit record first, which is
            // ignored here. Locate the destination by key so both layouts work.
            let dest_ai = ctx
                .remaining_accounts
                .iter()
                .find(|ai| ai.key() == exit_program)
                .ok_or(FairError::InvalidExitMode)?;
            // Structural constraints on the destination: it may not be an executable program
            // account, one of our own accounts, a token account or an upgrade-loader account,
            // and it must be a rent-exempt live account. Rent exemption is judged from the
            // account's actual data length so data-bearing PDAs are checked correctly.
            require!(
                *dest_ai.owner != anchor_lang::system_program::ID,
                FairError::InvalidParameter
            );
            require!(!dest_ai.executable, FairError::InvalidParameter);
            require!(
                !token_like_owner(dest_ai.owner)
                    && *dest_ai.owner != crate::ID
                    && !loader_owned(dest_ai.owner),
                FairError::InvalidParameter
            );
            require!(
                anchor_lang::solana_program::rent::Rent::get()?
                    .is_exempt(dest_ai.lamports(), dest_ai.data_len()),
                FairError::InvalidParameter
            );
        }
        _ => {
            require!(
                exit_program == Pubkey::default() && exit_data_hash == [0u8; 32],
                FairError::InvalidExitMode
            );
        }
    }

    let (quote_reserve, pool_creator) = verify_curve_backed_mint(
        &ctx.accounts.allowed_curve,
        &ctx.accounts.dbc_program,
        &ctx.accounts.dbc_config,
        &ctx.accounts.dbc_pool,
        &ctx.accounts.child_mint,
        false,
    )?;

    // The child pool creator must be transferred to this token's own token_config PDA: curve fees only accept the creator's signature, and if it stays with the keeper or anyone else the money never reaches the protocol.

    require!(
        ctx.accounts.allowed_curve.pool_creator_off >= 8,
        FairError::InvalidParameter
    );
    require_keys_eq!(
        pool_creator,
        ctx.accounts.token_config.key(),
        FairError::CurveShapeMismatch
    );

    let now = Clock::get()?.unix_timestamp;
    let mint_key = ctx.accounts.child_mint.key();

    let tc = &mut ctx.accounts.token_config;
    tc.mint = mint_key;
    // The 85% destination is attributed to the signer: the pool creator is the token_config PDA, which collects fees and is not the recipient.
    tc.creator = ctx.accounts.creator.key();
    tc.is_mother = false;
    tc.name = meta.name;
    tc.symbol = meta.symbol;
    tc.uri = meta.uri;
    tc.exit_mode = exit_mode;
    tc.exit_program = exit_program;
    tc.exit_data_hash = exit_data_hash;
    // The exit is fixed at this moment: none of the three exits has a setter, so no party can change where the 85% goes after launch. This is the public commitment and the on-chain basis for the whitepaper claim that the choice is immutable; exit_mode is the whole answer.

    tc.curve_pool = ctx.accounts.dbc_pool.key();
    tc.curve_config = ctx.accounts.dbc_config.key();
    tc.pool = Pubkey::default();
    tc.position = Pubkey::default();
    tc.position_nft = Pubkey::default();
    tc.init_at = now;
    tc.migrated = false;
    tc.bump = ctx.bumps.token_config;

    let receipt = &mut ctx.accounts.launch_receipt;
    receipt.mint = mint_key;
    receipt.mother_mint = ctx.accounts.config.mother_mint;
    receipt.pool = ctx.accounts.dbc_pool.key();
    // The receipt records a person: the pool creator is already pinned to the token_config PDA and no longer useful for attribution.
    receipt.creator = ctx.accounts.creator.key();
    receipt.is_mother = false;
    receipt.raised_lamports = quote_reserve;
    receipt.at_slot = Clock::get()?.slot;
    receipt.at_time = now;
    receipt.bump = ctx.bumps.launch_receipt;

    let config = &mut ctx.accounts.config;
    config.token_count = config.token_count.saturating_add(1);

    // Fixed launch fee of 0.01 SOL from the payer to the operations vault, placed last: if any earlier assertion rejects, the whole transaction rolls back atomically, so money can never be charged without a token being launched. The amount is a constant with no setter, and only launches registered through this program pay it, since anyone building a pool directly bypasses both the curve-fee share and the migration binding.



    //
    // This must be a System program CPI and cannot edit lamports directly: the payer is a System-owned account, this program does not own it, and editing the balance directly is rejected as instruction spent from the balance of an account it does not own (the first local regression on 2026-12-09 failed exactly this way).



    anchor_lang::system_program::transfer(
        CpiContext::new(
            ctx.accounts.system_program.to_account_info(),
            anchor_lang::system_program::Transfer {
                from: ctx.accounts.creator.to_account_info(),
                to: ctx.accounts.ops_vault.to_account_info(),
            },
        ),
        CREATE_FEE_LAMPORTS,
    )?;

    emit!(LaunchRecorded {
        mint: mint_key,
        pool: ctx.accounts.dbc_pool.key(),
        is_mother: false,
        raised_lamports: quote_reserve,
    });
    Ok(())
}

#[event]
pub struct LaunchRecorded {
    pub mint: Pubkey,
    pub pool: Pubkey,
    pub is_mother: bool,
    pub raised_lamports: u64,
}

#[event]
pub struct MotherMintPrecommitted {
    pub mint: Pubkey,
}


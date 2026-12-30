use anchor_lang::prelude::*;

#[error_code]
pub enum FairError {
    #[msg("caller is not admin")]
    Unauthorized,
    #[msg("no pending admin")]
    NoPendingAdmin,
    #[msg("config is paused")]
    Paused,
    #[msg("config already initialized")]
    AlreadyInitialized,

    #[msg("mother mint not created yet")]
    MotherMintMissing,
    #[msg("mother mint already created")]
    MotherMintExists,
    #[msg("token config already exists for this mint")]
    TokenConfigExists,
    #[msg("token config not found")]
    TokenConfigMissing,
    #[msg("exit route already locked")]
    ExitLocked,
    #[msg("exit data hash mismatch")]
    ExitDataHashMismatch,
    #[msg("invalid exit mode for this token")]
    InvalidExitMode,
    #[msg("exit mode not configured")]
    ExitNotConfigured,

    #[msg("curve whitelist entry inactive")]
    CurveNotAllowed,
    #[msg("damm whitelist entry inactive")]
    DammNotAllowed,
    #[msg("dbc program mismatch")]
    DbcProgramMismatch,
    #[msg("dbc config mismatch")]
    DbcConfigMismatch,
    #[msg("curve account owner mismatch")]
    CurveOwnerMismatch,
    #[msg("target curve config fee does not match the protocol fee")]
    CurveFeeMismatch,
    #[msg("curve shape mismatch")]
    CurveShapeMismatch,
    #[msg("pool mint ordering violated")]
    PoolSortViolation,
    #[msg("mint supply is not the platform total supply")]
    SupplyMismatch,
    #[msg("mint authority or freeze authority is still live")]
    MintNotImmutable,
    #[msg("leftover receiver is not this program's dev vault")]
    LeftoverReceiverMismatch,
    #[msg("launch already recorded")]
    LaunchAlreadyRecorded,
    #[msg("launch not recorded")]
    LaunchNotRecorded,
    #[msg("pool not bound yet")]
    PoolNotBound,
    #[msg("pool already bound")]
    PoolAlreadyBound,

    #[msg("nothing to split")]
    NothingToSplit,
    #[msg("below auto-execute threshold")]
    BelowThreshold,
    #[msg("vault destination mismatch")]
    VaultMismatch,
    #[msg("insufficient vault balance")]
    InsufficientVaultBalance,
    #[msg("sol transfer failed")]
    TransferFailed,

    #[msg("dev vesting not started")]
    VestingNotStarted,
    #[msg("dev vesting nothing claimable")]
    VestingNothingClaimable,

    #[msg("dividend round closed")]
    RoundClosed,
    #[msg("dividend round not found")]
    RoundNotFound,
    #[msg("dividend already claimed")]
    AlreadyClaimed,
    #[msg("invalid merkle proof")]
    InvalidProof,
    #[msg("round over-claimed")]
    RoundOverClaimed,
    #[msg("amount exceeds round total")]
    AmountTooLarge,

    #[msg("arithmetic overflow")]
    MathOverflow,
    #[msg("invalid parameter")]
    InvalidParameter,
    #[msg("unsupported account version")]
    UnsupportedVersion,
    #[msg("position does not belong to this pool/nft")]
    InvalidPosition,
    #[msg("only the original pool creator can register this token")]
    NotPoolCreator,
    #[msg("damm pool fee does not match the protocol post fee")]
    DammFeeMismatch,
    #[msg("damm config is public: anyone could pre-create the migration pool")]
    DammConfigIsPublic,
    #[msg("damm config is not the one recorded by allow_damm")]
    DammConfigMismatch,
    #[msg("damm config pool_creator_authority is not this DBC program's pool_authority")]
    DammConfigAuthorityMismatch,
    #[msg("metadata name exceeds 32 bytes")]
    MetadataNameTooLong,
    #[msg("metadata symbol exceeds 10 bytes")]
    MetadataSymbolTooLong,
    #[msg("metadata uri exceeds 48 bytes")]
    MetadataUriTooLong,
    #[msg("mint carries no Token-2022 metadata to register")]
    MetadataMissing,
    #[msg("mint metadata belongs to a different mint")]
    MetadataMintMismatch,

    #[msg("token is retired")]
    TokenRetired,
    #[msg("mother relaunch receipt is missing or invalid")]
    InvalidReceipt,
    #[msg("new mother mint or dbc config does not match the relaunch receipt")]
    ReceiptMismatch,
    #[msg("mother relaunch has already been executed")]
    ResetAlreadyDone,
    #[msg("token config still holds excess lamports")]
    TokenConfigHasExcess,
    #[msg("legacy protocol vaults still hold non-rent lamports")]
    LegacyVaultsNotEmpty,
    #[msg("legacy vault drain is only allowed before reset")]
    LegacyDrainClosed,
    #[msg("zero-holder report hash and slot are required")]
    InvalidZeroHolderProof,
    #[msg("config must be paused before reset")]
    ResetRequiresPause,
    #[msg("mother mint is already precommitted")]
    MotherMintAlreadyPrecommitted,
    #[msg("mother mint does not match the precommitted mint")]
    MotherMintMismatch,
    #[msg("planned mother mint account already exists")]
    PlannedMotherMintExists,
    #[msg("precommit target account is already occupied")]
    PrecommitAccountOccupied,
    #[msg("precommitted mother mint cannot be launched as a child")]
    MotherMintCannotBeChild,
    #[msg("child mint must end with VAUL")]
    ChildMintSuffixInvalid,
    #[msg("mother mint is not launched and migrated")]
    MotherMintNotLaunched,

    #[msg("pool is not a vesting-mode child pool")]
    NotVestingPool,
    #[msg("mother token is not reclaimable through this path")]
    MotherNotReclaimable,
    #[msg("vesting binding is missing or mismatched")]
    VestingBindingMissing,
    #[msg("vesting liquidity is not mature")]
    VestingNotMature,
    #[msg("dead-pool streak account is missing or mismatched")]
    DeadPoolStreakMissing,
    #[msg("dead-pool streak has not reached seven days")]
    DeadPoolNotQualified,
    #[msg("dead-pool notice is missing or mismatched")]
    DeadPoolNoticeMissing,
    #[msg("dead-pool exit window has not elapsed")]
    DeadPoolExitWindowNotElapsed,
    #[msg("dead-pool reclaim is paused")]
    DeadPoolReclaimPaused,
    #[msg("dead-pool LP has already been reclaimed")]
    DeadPoolAlreadyReclaimed,
    #[msg("reward ATA is missing")]
    RewardAtaMissing,
    #[msg("reward account does not match the pool")]
    RewardAccountMismatch,
    #[msg("reward mint conflicts with base, WSOL or position NFT")]
    RewardMintConflict,
    #[msg("reward token program is unsupported or carries unverified extensions")]
    RewardTokenProgramUnsupported,
    #[msg("unexpected remaining accounts for reward slots")]
    UnexpectedRemainingAccounts,
}

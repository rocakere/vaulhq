//! Registration entry that reads the token metadata from the mint instead of the instruction.
//!
//! `create_child_token_v2` still carries name/symbol/uri in its instruction data. In the same
//! transaction the curve program already writes those three strings into the child mint's
//! Token-2022 metadata while creating the pool, and the mint signs here anyway, so the copy in
//! the instruction data is redundant: 102 bytes on the worst-case launch. The exit payload is
//! redundant too, because Creator and MotherLiquidity carry none, which costs another 62 bytes
//! for a pair of zero fields. Removing both keeps the account list, the economics and the
//! `TokenConfig` layout exactly as v2 writes them.
use anchor_lang::prelude::*;

use crate::errors::FairError;
use crate::instructions::mint::{
    create_child_token_impl, verify_child_mint, CreateChildToken, TokenMeta, CHILD_NAME_MAX,
    CHILD_SYMBOL_MAX, CHILD_URI_MAX,
};
use crate::state::ExitMode;

/// Token-2022 `ExtensionType::TokenMetadata`.
const EXT_TOKEN_METADATA: u16 = 19;
/// Token-2022 mint layout: 82 bytes of mint state, zero padding up to 165, the account-type byte
/// (`AccountType::Mint` = 1) at 165, then the TLV stream.
const TLV_START: usize = 166;

/// Register a child token using the metadata the curve program already stored on the mint.
///
/// `exit_program` and `exit_data_hash` are optional because only the External exit carries a
/// payload; `None` is passed to the shared implementation as the zero values v2 expects, so the
/// stored `TokenConfig` is byte-for-byte what v2 would have written for the same launch.
pub fn create_child_token_v3(
    ctx: Context<CreateChildToken>,
    exit_mode: ExitMode,
    exit_program: Option<Pubkey>,
    exit_data_hash: Option<[u8; 32]>,
) -> Result<()> {
    verify_child_mint(&ctx.accounts.config, &ctx.accounts.child_mint.key())?;
    let info = ctx.accounts.child_mint.to_account_info();
    let mint_key = info.key();
    let data = info.try_borrow_data()?;
    let meta = meta_from_tlv(&data, &mint_key)?;
    drop(data);
    create_child_token_impl(
        ctx,
        meta,
        exit_mode,
        exit_program.unwrap_or_default(),
        exit_data_hash.unwrap_or([0u8; 32]),
    )
}

fn meta_from_tlv(data: &[u8], expected: &Pubkey) -> Result<TokenMeta> {
    // A mint without extensions is exactly 82 bytes, so there is nothing to read: fail loudly
    // instead of registering a token whose stored name would be empty.
    require!(data.len() > TLV_START, FairError::MetadataMissing);
    require_eq!(data[TLV_START - 1], 1u8, FairError::MetadataMissing);

    let mut off = TLV_START;
    while off + 4 <= data.len() {
        let ty = u16::from_le_bytes([data[off], data[off + 1]]);
        let len = u16::from_le_bytes([data[off + 2], data[off + 3]]) as usize;
        if ty == 0 && len == 0 {
            break;
        }
        let start = off + 4;
        require!(start + len <= data.len(), FairError::MetadataMissing);
        if ty == EXT_TOKEN_METADATA {
            return parse_token_metadata(&data[start..start + len], expected);
        }
        off = start + len;
    }
    err!(FairError::MetadataMissing)
}

fn parse_token_metadata(p: &[u8], expected: &Pubkey) -> Result<TokenMeta> {
    // update_authority (32) + mint (32), then three borsh strings.
    require!(p.len() >= 64 + 12, FairError::MetadataMissing);
    let mut stored = [0u8; 32];
    stored.copy_from_slice(&p[32..64]);
    // The embedded mint is the spoofing guard: metadata written for another mint cannot be
    // replayed here.
    require_keys_eq!(Pubkey::new_from_array(stored), *expected, FairError::MetadataMintMismatch);

    let (name_at, name_end) = str_bounds(p, 64)?;
    let (symbol_at, symbol_end) = str_bounds(p, name_end)?;
    let (uri_at, uri_end) = str_bounds(p, symbol_end)?;

    let name = &p[name_at..name_end];
    let symbol = &p[symbol_at..symbol_end];
    let uri = &p[uri_at..uri_end];

    require!(!name.is_empty(), FairError::MetadataMissing);
    require!(name.len() <= CHILD_NAME_MAX, FairError::MetadataNameTooLong);
    require!(symbol.len() <= CHILD_SYMBOL_MAX, FairError::MetadataSymbolTooLong);
    require!(uri.len() <= CHILD_URI_MAX, FairError::MetadataUriTooLong);

    let mut fixed = TokenMeta {
        name: [0u8; 32],
        symbol: [0u8; 10],
        uri: [0u8; 200],
    };
    fixed.name[..name.len()].copy_from_slice(name);
    fixed.symbol[..symbol.len()].copy_from_slice(symbol);
    fixed.uri[..uri.len()].copy_from_slice(uri);
    Ok(fixed)
}

fn str_bounds(p: &[u8], off: usize) -> Result<(usize, usize)> {
    require!(off + 4 <= p.len(), FairError::MetadataMissing);
    let n = u32::from_le_bytes([p[off], p[off + 1], p[off + 2], p[off + 3]]) as usize;
    require!(off + 4 + n <= p.len(), FairError::MetadataMissing);
    Ok((off + 4, off + 4 + n))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mint_account(name: &str, symbol: &str, uri: &str, mint: &Pubkey) -> Vec<u8> {
        let mut payload = Vec::new();
        payload.extend_from_slice(&[0u8; 32]); // update_authority = None
        payload.extend_from_slice(mint.as_ref());
        for s in [name, symbol, uri] {
            payload.extend_from_slice(&(s.len() as u32).to_le_bytes());
            payload.extend_from_slice(s.as_bytes());
        }
        let mut account = vec![0u8; TLV_START];
        account[TLV_START - 1] = 1;
        account.extend_from_slice(&EXT_TOKEN_METADATA.to_le_bytes());
        account.extend_from_slice(&(payload.len() as u16).to_le_bytes());
        account.extend_from_slice(&payload);
        account
    }

    #[test]
    fn reads_the_three_strings() {
        let mint = Pubkey::new_unique();
        let buf = mint_account("Fair Child", "FCH", "https://fairbackers.com/m/abcd", &mint);
        let meta = meta_from_tlv(&buf, &mint).unwrap();
        assert_eq!(&meta.name[..9], b"Fair Chil");
        assert_eq!(&meta.symbol[..3], b"FCH");
        assert_eq!(&meta.uri[..29], b"https://fairbackers.com/m/abc");
    }

    #[test]
    fn rejects_metadata_of_another_mint() {
        let mint = Pubkey::new_unique();
        let other = Pubkey::new_unique();
        let buf = mint_account("A", "A", "u", &other);
        assert!(meta_from_tlv(&buf, &mint).is_err());
    }

    #[test]
    fn rejects_a_mint_without_extensions() {
        let mint = Pubkey::new_unique();
        let buf = vec![0u8; 82];
        assert!(meta_from_tlv(&buf, &mint).is_err());
    }

    #[test]
    fn rejects_an_over_long_name() {
        let mint = Pubkey::new_unique();
        let buf = mint_account(&"N".repeat(CHILD_NAME_MAX + 1), "S", "u", &mint);
        assert!(meta_from_tlv(&buf, &mint).is_err());
    }

    #[test]
    fn walks_past_a_metadata_pointer_extension() {
        let mint = Pubkey::new_unique();
        // MetadataPointer (type 18, 64-byte payload) in front of the real metadata entry.
        let mut account = vec![0u8; TLV_START];
        account[TLV_START - 1] = 1;
        account.extend_from_slice(&18u16.to_le_bytes());
        account.extend_from_slice(&64u16.to_le_bytes());
        account.extend_from_slice(&[7u8; 64]);
        let tail = mint_account("Fair", "FR", "https://fairbackers.com/m/xy", &mint);
        account.extend_from_slice(&tail[TLV_START..]);
        let meta = meta_from_tlv(&account, &mint).unwrap();
        assert_eq!(&meta.name[..4], b"Fair");
    }
}
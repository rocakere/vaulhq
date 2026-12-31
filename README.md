# Vaul · fair-core v1 — on-chain program source

This repository contains the program source for Vaul's on-chain launch program, published for
`solana-verify` reproducible builds and third-party review. Nothing else lives here: no front end, no
scripts, no operational notes.

## Release candidate (frozen 2026-12-31)

| Item | Value |
| --- | --- |
| Program ID | `fairMPLfy3SzF2zXoM326YFg4K4dku3b79Nq44JJd7f` |
| Program name | `fair-core` (crate name kept for build and IDL compatibility) |
| Status | Release candidate frozen for the next program upgrade. Devnet has been upgraded to this build (2026-12-31); mainnet has not and still runs the previous 39-instruction build. |
| Upgrade authority | mainnet `9G94KPpvS297Fk9DgH8oi1aif2hbBkdEqutWiV6HnoCb` (cold wallet 1) · devnet `JAw2puwRMQ3z29sv7LnHn5x12SprJfVhCg6qQUeq4DHk` — neither revoked |
| Instruction count | 38 |
| Artifact | `fair_core.so`, 1,184,200 B |
| Artifact sha256 | `930bcd42d06982c9de945e8b9c2e739a5ec20d7200ebef2af4dfd0fb676e12f3` |
| IDL | `idl/fair_core.json` |
| IDL sha256 | `b972796bd2164d8244cfd931d9b748c3e80295d1365337a3d2e04a8534046ae1` |
| Devnet on-chain match | Devnet ProgramData `HJSj1sjnHrHvPTLoEZvDdNeB3p7gsoqusEHS1XS5XbpS` holds an ELF with exactly this sha256 (1,184,200 B, read over RPC on 2026-12-31 after upgrade) |
| Mainnet on-chain match | Not upgraded to this candidate yet; mainnet currently holds the previous 39-instruction ELF (`a34e2056…bb04`, read over RPC on 2026-12-31) |
| Verification | Local `solana-verify build --library-name fair_core --arch v3 --base-image solanafoundation/solana-verifiable-build:4.4.1` reproduces the same ELF (program hash `702bcc11…b99d`); not submitted for a new on-chain `solana-verify` record yet |
| Toolchain | Solana/Agave **v4.4.1** (SBPF v3) + Anchor **0.31.0** |
| Build command | `cargo build-sbf --manifest-path programs/fair-core/Cargo.toml -- --locked` |

`RC_FREEZE.json` is the machine-readable freeze record for this release candidate.

## Reproduce the build

```bash
git clone https://github.com/rocakere/vaulhq
cd vaulhq
cargo build-sbf --manifest-path programs/fair-core/Cargo.toml -- --locked
sha256sum target/deploy/fair_core.so
sha256sum idl/fair_core.json
```

`--arch v3` / SBPF v3 is mandatory on current Solana clusters. For verifiable-build submission, use
`solana-verify build --library-name fair_core --arch v3`.

## Changes in this candidate (relative to the previous build)

1. Curve graduation threshold is now **100 SOL** (`MIGRATION_QUOTE_THRESHOLD = 100 * 1_000_000_000`).
2. Supply splits: mother token **70% curve / 25% migration pool / 5% reserve**; child tokens
   **74% curve / 26% migration pool / 0% reserve**.
3. Adds `retire_old_mother_and_relaunch` and `drain_legacy_vaults` for the one-time
   replacement of the previous mother token and cleanup of legacy vault balances before relaunch.
4. Existing hardening retained: `bind_pool` rejects a public creator authority (`DammConfigIsPublic`);
   `verify_damm_pool` checks owner, length, discriminator and `layout_version`; `add_liquidity_vault`
   requires the `config.ops` signer; quote floor uses 256-bit arithmetic; whitelist rows carry the DAMM
   pool layout version and discriminator.
5. Hardening pass (2026-12-31): removes `retire_token` (38 instructions); adds legacy-vault rent checks
   to `retire_old_mother_and_relaunch`; enforces ExitMode-aware child fee recipients; validates DAMM
   pool vaults and authorities in fee, buyback and liquidity paths; uses checked arithmetic for splits,
   rewards, vesting and dividend accounting; keeps the rent floor in `add_liquidity_vault`.

## Economic parameters hard-coded in the program

- Launch fee **0.01 SOL** (`CREATE_FEE_LAMPORTS`), transferred from the creator into `config.ops_vault`
  at the end of `create_child_token`; any earlier check failing reverts the whole transaction, so a
  creator is never charged for a mint that did not happen.
- Curve graduation threshold is **exactly 100 SOL on a total supply of 1,000,000,000**; any deviation
  fails with `CurveShapeMismatch`. It is a checked invariant, not a recommendation.
- Mother token supply split: **70% curve / 25% migration pool / 5% reserve**. Child token supply split:
  **74% curve / 26% migration pool / 0% reserve**.
- Fee splits: mother **40 / 30 / 20 / 10** (burn / dividends / liquidity / operations); child
  **85 / 10 / 5** (creator exit / buyback-and-burn / liquidity vault).
- Buyback is capped at **5 SOL per call** (`BUYBACK_MAX_LAMPORTS`) and can only be triggered by
  `config.ops`, a role that `set_ops` can rotate immediately, outside the two-step admin flow.
- Automatic liquidity tranche is **exactly 5 SOL** (`AUTO_EXEC_MIN_LAMPORTS`); once the vault holds
  more than that, anyone may call `add_liquidity_vault`.

## Three exit modes

`exit_mode` is written during `create_child_token` (0 = creator, 1 = mother liquidity vault,
2 = external program). There is no setter, no late binding and no fallback. The third exit validates
four conditions inside the instruction: the address is not the System Program, is not executable, is
not owned by this protocol, and the account exists.

## What can still change

Only three things, all requiring an admin signature: the three payout addresses
(`set_dividend_authority` / `set_ops_owner` / `set_ops`), whitelist registration and activation
(`allow_curve` / `set_curve_active` / `allow_damm` / `set_damm_active`), and `set_paused`. Admin
transfer is two-step (`propose_admin` → `accept_admin`).

There is no `set_params`, `close`, `migrate` or `set_upgrade_authority`, and no setter for any economic
constant (fees, thresholds, lock ratios, the 5% reserve, `dev_beneficiary`).

**The upgrade authority is deliberately not burned yet.** It is retained as a safety net until mainnet
is stable, and it is the single largest trust assumption in the current design.

## Why v0 was abandoned

v0 hard-coded external protocol addresses and account layouts into the bytecode, so once the authority
was revoked any external change would have halted the whole protocol. v1 moves the curve table, DAMM
pool offsets, expected fees and CPI discriminators into whitelist records (`AllowedCurve` /
`AllowedDamm`; one record = one layout generation plus one migration configuration). Adapting to an
external protocol becomes "create a new config → add a record → new tokens use the new record", while
old records keep serving old tokens with unchanged bytecode.

---

## 中文说明

本仓库只放 Vaul 链上发射程序的源码，用于 `solana-verify` 可复现构建与第三方核对；不放前端、脚本或内部笔记。

### 发布候选（2026-12-31 冻结）

| 项 | 值 |
| --- | --- |
| Program ID | `fairMPLfy3SzF2zXoM326YFg4K4dku3b79Nq44JJd7f` |
| 程序名 | `fair-core`（crate 名称保留，以兼容构建与 IDL） |
| 状态 | 发布候选已冻结，等待下一次升级。Devnet 已于 2026-12-31 升级到该构建；主网**尚未**升级，仍运行上一版 39 条指令构建。 |
| 升级权限 | 主网 `9G94KPpvS297Fk9DgH8oi1aif2hbBkdEqutWiV6HnoCb`（冷钱包1）· devnet `JAw2puwRMQ3z29sv7LnHn5x12SprJfVhCg6qQUeq4DHk`，均未弃权 |
| 指令数 | 38 |
| 构建产物 | `fair_core.so`，1,184,200 B |
| 产物 sha256 | `930bcd42d06982c9de945e8b9c2e739a5ec20d7200ebef2af4dfd0fb676e12f3` |
| IDL | `idl/fair_core.json` |
| IDL sha256 | `b972796bd2164d8244cfd931d9b748c3e80295d1365337a3d2e04a8534046ae1` |
| Devnet 链上核对 | devnet 的 ProgramData `HJSj1sjnHrHvPTLoEZvDdNeB3p7gsoqusEHS1XS5XbpS` 内 ELF 的 sha256 与本表完全一致（1,184,200 B，2026-12-31 升级后经 RPC 读取） |
| 主网链上核对 | 尚未升级到本候选；主网当前为上一版 39 条指令 ELF（`a34e2056…bb04`，2026-12-31 经 RPC 读取） |
| 验证状态 | 本地 `solana-verify build --library-name fair_core --arch v3 --base-image solanafoundation/solana-verifiable-build:4.4.1` 可复现同一 ELF（程序哈希 `702bcc11…b99d`）；尚未提交新的链上 `solana-verify` 记录 |
| 工具链 | Solana/Agave **v4.4.1**（SBPF v3）+ Anchor **0.31.0** |
| 构建命令 | `cargo build-sbf --manifest-path programs/fair-core/Cargo.toml -- --locked` |

`RC_FREEZE.json` 是本发布候选的机器可读冻结记录。

### 复现构建

```bash
git clone https://github.com/rocakere/vaulhq
cd vaulhq
cargo build-sbf --manifest-path programs/fair-core/Cargo.toml -- --locked
sha256sum target/deploy/fair_core.so
sha256sum idl/fair_core.json
```

必须使用 SBPF v3；提交可验证构建时使用 `solana-verify build --library-name fair_core --arch v3`。

### 本候选相对上一版本的改动

1. 曲线毕业门槛改为 **100 SOL**（`MIGRATION_QUOTE_THRESHOLD = 100 * 1_000_000_000`）。
2. 供给切分：母币 **70% 曲线 / 25% 迁移池 / 5% 预留**；子币 **74% 曲线 / 26% 迁移池 / 0% 预留**。
3. 新增 `retire_old_mother_and_relaunch`、`drain_legacy_vaults`，用于旧母币一次性替换与重发前的旧金库清理。
4. 保留原有加固：`bind_pool` 拒绝公共 creator authority（`DammConfigIsPublic`）；`verify_damm_pool`
   校验 owner / 长度 / 判别子 / `layout_version`；`add_liquidity_vault` 要求 `config.ops` 签名；报价地板使用
   256 位算术；白名单行携带 DAMM 池布局版本与判别子。
5. 安全加固（2026-12-31）：删除 `retire_token`（共 38 条指令）；`retire_old_mother_and_relaunch` 增加旧金库租金底线校验；按 ExitMode 校验子币手续费收款人；手续费、回购与流动性路径校验 DAMM 池金库及权限地址；分账、奖励、归属与分红记账使用检查算术；`add_liquidity_vault` 保留租金底线。

### 经济常量（写死在程序里）

- 发币费 **0.01 SOL**（`CREATE_FEE_LAMPORTS`），在 `create_child_token` 末尾转入 `config.ops_vault`；前面任一步失败整笔回滚，不会为失败的发币收费。
- 曲线毕业门槛**恰好 100 SOL / 10 亿总量**，偏离即 `CurveShapeMismatch`。
- 供给切分：母币 **70% / 25% / 5%**（曲线 / 迁移池 / 预留），子币 **74% / 26% / 0%**。
- 费用分账：母币 **40 / 30 / 20 / 10**（销毁 / 分红 / 加池 / 运营）；子币 **85 / 10 / 5**（创作者出口 / 回购销毁 / 加池金库）。
- 回购单笔上限 **5 SOL**，仅 `config.ops` 可调；加池档位恰好 **5 SOL**。

### 三个出口

`exit_mode` 在建币那一笔写死（0 = 创作者 / 1 = 母币加池金库 / 2 = 外接程序账户），无 setter、无事后绑定、无失败回落。
第三出口链上当场核验四条：非 System 程序持有、非可执行程序账户、非本协议 PDA、且已付租金。

### 还能改什么

只有三类操作、且全部要 admin 签名：收款地址（`set_dividend_authority` / `set_ops_owner` / `set_ops`）、白名单登记与启停
（`allow_curve` / `set_curve_active` / `allow_damm` / `set_damm_active`）、以及 `set_paused`。admin 移交为两步
（`propose_admin` → `accept_admin`）。不存在 `set_params` / `close` / `migrate` / `set_upgrade_authority`，经济常量没有 setter。

**升级权暂未放弃**：主网运行稳定前保留作兜底，这也是当前最大的单点信任假设。

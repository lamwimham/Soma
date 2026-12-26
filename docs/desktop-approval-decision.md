# Desktop approval mechanism decision

- Status: **Proposed** (the mechanism is selected; signed platform evidence is pending)
- Date: 2026-12-20
- Scope: M1 trusted L2 approval on macOS 14+ Apple silicon and Windows 11 x64
- Related: [Desktop security decisions](desktop-security.md), [#24](https://github.com/lamwimham/Soma/issues/24), [#30](https://github.com/lamwimham/Soma/issues/30), [#36](https://github.com/lamwimham/Soma/issues/36)

This record names the approval mechanism, its prerequisites, and the plan to validate it locally
before the final signed verification. It does not claim platform support: only evidence from the
signed hosts can complete #24.

## Context

An L2 approval must prove that the owner verified the exact action. The application builds
`ApprovalChallenge` version 2 and signs the compact tuple
`["soma.l2_approval",2,binding,nonce,max_uses,issued_at,expires_at]`. The host supplies an
`ApprovalVerifier` adapter; the kernel never trusts UI events. The verifier returns only a safe
evidence reference. The kernel then consumes the nonce and issues a single-use grant.

Requirements: offline operation, user presence verification, binding to the exact challenge,
cancellation and locked-device failure closed, no secrets in evidence, and a path that can be
verified on both launch platforms.

## Options considered

| Option | How it works | Main strengths | Main costs |
| --- | --- | --- | --- |
| A. Passkey / WebAuthn platform authenticator | Platform authenticator signs a WebAuthn assertion for the RP | Standards-based, usable across devices later, hardware-backed | Native app association needs an RP/associated-domains setup and signing; more moving parts for a local-only approval |
| B. OS-backed user-verification key per platform | A device-bound signing key protected by the platform user-presence policy signs the challenge bytes | Offline, no RP domain needed for local approval, direct binding to our challenge, one verifier contract | Secure Enclave/Hello specifics need signed builds; recovery is device-local |
| C. Companion-device approval | Phone approves the desktop action | Strong human separation | Out of scope for M1; multi-device identity is M4 |

## Decision

Use **option B for M1**: a platform-protected, device-bound signing key that requires user
verification, signing the exact approval challenge, with one `ApprovalVerifier` adapter per OS.

- macOS: a P-256 key in the Secure Enclave (or, where unavailable, a Keychain item with user
  presence access control) signs the challenge. `LocalAuthentication` can gate the use.
- Windows: a Windows Hello-protected key created through `KeyCredentialManager` (or an equivalent
  TPM-backed CNG key) signs the challenge after Hello verification.

Reasons:

1. Local-first M1 does not need an RP domain or associated domains for approval.
2. The signed value is exactly our versioned challenge tuple, so the existing binding and
   replay rules are preserved.
3. The verifier stays a small platform adapter behind the current kernel port.
4. Passkey/WebAuthn remains the natural M4 path when approval evidence must move between devices;
   choosing it now would add signing and domain prerequisites that M1 does not need.

## Approval modes

The desktop host exposes one approval port for approval-gated L2 actions, with three platform
modes selected by `SOMA_APPROVAL_MODE`:

| Mode | Behavior | Use |
| --- | --- | --- |
| `prompt` (default) | Every approval-gated L2 action requires platform user verification | Release default for lower permission modes |
| `session:<seconds>` | First confirmation delegates the same action scope (action, destination, data scope) for up to 86400 seconds; restart or expiry clears it | Opt-in convenience |
| `auto` | No platform verification; development only and logged as such | Local debugging |

User-initiated model sends are auto-approved by the desktop `ApprovalRouter` with app-key
evidence and do not consult these modes. The app-bar **Permissions** mode (modeled on DeepSeek
Harness) controls the remaining L2 actions: **Read Only** and **Workspace Write** (default) use
the approval modes above, while **Full Access** auto-approves them with app-key evidence.
**Read Only** additionally blocks workspace file writes. Every path still runs challenge
binding, policy evaluation, single-use grant issuance, and audit; session delegation only
replaces repeated user verification for the same scope. The session cache is in memory, per
process, and is cleared on restart.

## Platform prerequisites and limitations

| Item | macOS | Windows |
| --- | --- | --- |
| User verification | Touch ID / Apple Watch via `LocalAuthentication` | Windows Hello |
| Key protection | Secure Enclave (preferred) or Keychain access control | TPM-backed key, Hello-protected |
| Signing prerequisites | Developer ID Application identity, notarization, keychain access group entitlement | Signed executable or MSIX identity; code-signing certificate |
| Unsigned development | Keychain + `LocalAuthentication` prompt can validate the flow; Secure Enclave behavior is not formally validated | Hello prompt can be exercised, but packaged/signed behavior differs |
| Locked or unavailable device | Verification fails closed | Verification fails closed |
| Recovery | Device-bound; re-enrollment is a host user action | Device-bound; re-enrollment is a host user action |

Important: the local unsigned spike is **development evidence only**. It can validate prompt,
cancellation, challenge binding, and locked-device behavior, but it cannot support a claim of
platform support. Only the signed hosts satisfy #24.

## Verification plan (local first, signed last)

1. **Local development spike (no signing required)**
   - macOS: sign the challenge with a Keychain key gated by `LocalAuthentication`; record
     success, cancel, locked session, and changed-challenge rejection.
   - Windows (development machine or VM): exercise the Hello prompt and challenge signing
     without claiming packaged behavior.
   - Keep the headless fake verifier separate; label this evidence as local.
2. **Signed verification (#24, final delivery phase)**
   - macOS 14+ Apple silicon: signed and notarized host, Secure Enclave key, evidence of success,
     cancellation, locked device, changed challenge rejection.
   - Windows 11 x64: signed host, Hello-protected key, the same evidence.
   - Record OS versions, architecture, signing context, and the verifier integration decision.
3. **Update the [M1 acceptance matrix](m1-acceptance.md)** with the signed evidence and close
   #24, then #30.

## Signing and release inputs needed later

- Apple: Developer ID Application certificate, notarization credentials, Team ID, and the
  keychain access group entitlement for the app.
- Windows: code-signing certificate or MSIX identity, and a Windows 11 x64 machine or runner.
- CI: secrets for signing are not required for the local spike; they are required only for the
  final signed evidence.

## M2 handoff

The desktop composition root (#36) supplies the `ApprovalVerifier`. Until the platform adapter
lands, #36 uses the development verifier and must not present the flow as platform-verified. The
kernel, gateway, grant store, and audit contracts do not change when the adapter is swapped.

## Open questions

- Whether Secure Enclave keys can be created under the chosen development signing setup before
  the notarized build exists.
- Whether the Windows host requires MSIX packaging for the chosen Hello API path.
- Enrollment, re-enrollment, and device-loss recovery UX (M4 owns cross-device recovery).
- Whether passkey becomes the preferred M4 approval path once device pairing exists.
## Amendment: application-level signing with an OS presence gate

Agreed after M1 review: M1 does not require a Developer ID/notarized or Authenticode-signed build for
harness evidence. The approved mechanism is:

- **Approval signature**: the app owns a 32-byte HMAC key stored in the platform keychain
  (`com.soma.agent.approval` / `challenge-signing-key`). Each approval signs the version 2 challenge
  signing bytes; the verifier recomputes and compares in constant time.
- **User presence**: signing/verification still requires the OS-backed confirmation
  (LocalAuthentication `DeviceOwnerAuthentication` on macOS; Windows Hello when the Windows adapter
  lands). Cancellation, locked-device, or unavailable verification fails closed before any grant.
- **Code signing**: M1 harness evidence may use ad-hoc/local signing on macOS (and a local test
  certificate on Windows) to prove the OS verification path. Developer ID/notarization and
  Authenticode signing move to M2 packaging; platform support is claimed only for hosts where the
  mechanism was actually exercised.

Consequences: the approval guarantee is "app key + OS user presence", not an OS-held signing
credential. Any process running as the user cannot forge evidence without the keychain item, but a
malicious same-user process with keychain access could; L3 actions must keep requiring explicit
trusted-device interaction. Windows support remains unverified until the adapter and platform
evidence exist.


## UX amendment

Approval is presented as an explained decision, not an opaque system prompt: the sheet shows the
normalized action, target, data scope, artifact, risk, and expiry, and offers `Deny` / `Allow once` /
`Allow for 5 minutes` for the same action scope. OS presence remains the final gate. The scoped
choice is explicit, visible, revocable, and never created by a model or plugin. See
[Desktop approval experience](desktop-approval-ux.md).

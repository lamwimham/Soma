# Desktop localization contract

English (`en`) is the source catalog and fallback for the desktop MVP. The presentation layer selects and formats messages. Domain and application contracts expose typed values and stable codes so translated wording can evolve independently. [Development guide](../AGENTS.md#maintenance-language-and-internationalization)

## Message ownership

| Surface | Owner | Examples |
| --- | --- | --- |
| Desktop conversation and settings | Desktop presentation | Navigation, send and retry actions, empty states, provider settings, and offline status. |
| Application outcome | Application owns codes and details. Desktop presentation owns text. | Missing input, model provider unavailable, credential unavailable, and persistence failure. |
| Tool results and Results shelf | Application owns outcome types and values. Desktop presentation owns labels and formatting. | Tool name, outcome (`result`/`error`), summary, call id, and the preview of the raw structured body. |
| Accessibility | The presentation component that owns the control | Accessible names and status announcements for the composer, send/Stop buttons, Results shelf, approval card, setup card, and preview dialog. |
| Approval | Host owns the approved action facts. The approval presentation owns headings, explanations, and buttons. | Destination, resource, recipients, expiry, and approve or reject actions. |

## Locale and message resolution

Use BCP 47 tags. Find a supported catalog from the explicit user preference, then the platform preference, then `en`. Each preference can match an exact supported tag or a supported less-specific language tag. Fall back to the equivalent English message when the selected catalog lacks the key. The English catalog must cover every application-authored user-facing message.

Use stable message keys and named arguments. Keep sentence order and plural rules in catalog entries. For example, the application can return `{"code":"invalid_request","details":{"reason":"empty_message","index":2}}`. The presentation selects `model.error.empty_message`, passes `messageNumber: 3`, and renders `Message {messageNumber} is empty.` in English. Provider failure maps to `model.error.provider_unavailable`. The UI never displays transport errors as its message catalog source. [Application contracts](../crates/app/README.md)

Format times, numbers, and currencies using the selected locale at display time. Keep UTC timestamps, exact numeric values, and currency codes in structured state. Preserve the language of conversations and model output. Keep IPC fields, SDK codes, event IDs, and signatures independent of the selected locale.

## Maintenance and delivery

- Update the English catalog with the feature that introduces a message. Keep message keys stable where the meaning stays the same. Translation reviews compare message intent, named argument sets, plurals, accessibility, and layout to the English source revision.
- M2 ships English messages for the desktop conversation, first-run settings, inline approval, tool results/Results shelf, accessibility labels, and error paths. Check catalog coverage, missing-key fallback, matching argument names, and layout with a pseudo-locale or a second catalog.
- M3 localizes approval explanations and tool results. Compare the same structured request in two locales and verify that the visible destination, resource, recipient, and exact amount still match the action. Switching language leaves the canonical request, digest, grant scope, and approval binding identical. An action change requires fresh approval.
- Select the first additional production locale after the catalog-backed product is available and its translation and release coverage can be reviewed. [Internationalization rollout](development-roadmap.md#internationalization-rollout)

## Implementation note

`agent_app::catalog` implements the presentation-boundary contract: strict BCP 47 locale tags,
explicit-then-platform-then-English resolution, named-argument templates with validation, a
missing-key fallback to English and then to the stable key, and a pseudo-localized catalog used
to verify key coverage and placeholder parity. The desktop shell renders only catalog output.

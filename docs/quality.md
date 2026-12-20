# Document quality

`quality::analyze` returns findings for the shared severity registry. These
checks have no numeric thresholds. Template contents are excluded.

- `accessibility.invalid-role` flags a role list with no recognized concrete
  role. A recognized fallback is accepted. The vocabulary includes common
  publishing and graphics extensions. Element-specific role restrictions are
  outside this check.
- `accessibility.broken-idref` checks ARIA active descendants, controls,
  descriptions, details, error messages, flow targets, labels and ownership
  against case-sensitive IDs anywhere in the document. Active descendants
  require a single target.
- Document checks cover missing or non-HTML doctypes, repeated base href,
  charset and viewport declarations, and declarations outside the head.
  Doctype checks skip fragments. The parser can repair markup, so omitted or
  repeated literal head tags cannot be inferred reliably.
- `document.cross-origin-base` reports a first base href that changes the
  HTTP(S) origin used for relative links. Intentional CDN bases may trigger it.
- `link.localhost` covers localhost and its subdomains, loopback addresses
  and unspecified addresses. `link.staging` looks for stage, staging, dev,
  development, preview, sandbox or uat labels before the final domain label,
  plus .local and .test hosts. `link.placeholder` covers reserved example and
  invalid domains. These names are heuristics and can identify intentional
  examples. Same-host URLs are skipped.

Host checks resolve HTTP(S) links, resource URLs, responsive image candidates
and form destinations against the first base href. Evidence includes the
element, attribute and target origin. No network requests are made.

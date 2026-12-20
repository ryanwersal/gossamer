# Local link checking

Call `local::scan(&paths, root)` with UTF-8 files, directories or glob patterns.
For example, `["README.md", "docs/**/*.md", "public"]` checks a single file,
Markdown at any depth under `docs`, and all supported documents under `public`.
Quote globs in a shell. A single `*` stays within a path component.
Each source path is parsed once. Rayon parses files in parallel and results
are collected in path order. Set `RAYON_NUM_THREADS` to limit parser workers
on memory-constrained machines. Parsed HTML and Markdown IDs are reused when
checking links between source files.
Missing inputs, unmatched globs and read failures return errors.

Directory and glob discovery includes Markdown (`.md`, `.markdown`, `.mdown`,
`.mkd`), HTML (`.html`, `.htm`) and text (`.txt`, `.text`) regardless of
extension case. Explicit files with other extensions are treated as plain text.
Plain text supplies bare HTTP(S) URLs. Markdown and HTML also supply `href`,
`src` and `poster` attributes, including Markdown links, references and images.
Markdown code spans and code blocks do not contribute links or headings.

## Resolution

- Relative links start in the source file's directory. A fragment alone points
  into the source. A leading slash uses the supplied root, or the filesystem
  root when omitted. The root does not restrict access to other paths.
- Queries do not affect file lookup. Paths and fragments are percent-decoded.
  Files of any type and existing directories are valid destinations.
- Nonempty fragments are checked against case-sensitive HTML IDs and named
  anchors, including those embedded in Markdown. Directory fragments use
  `index.html` when present. Other file formats receive existence checks only.
  Linked documents outside the inputs are read for anchors as needed without
  scanning their outgoing links.
- Markdown headings use explicit IDs such as `## Usage {#start}` or generate
  slugs from lowercase heading text including inline code. Letters, numbers,
  underscores and hyphens survive, and whitespace becomes hyphens.
  Repeated `## Try It!` headings yield `try-it`, `try-it-1`, `try-it-2`.
- HTTP(S) links are returned as source filename and URL pairs, including
  fragments. Protocol-relative links use HTTPS. No network requests are made.
  Other schemes besides local file URLs are ignored.

## Findings

| Rule | Default | Meaning |
| --- | --- | --- |
| `local.missing-file` | error | The local target does not exist. |
| `local.missing-fragment` | error | The document exists but the fragment is absent. |

The finding URL is the source filename and evidence is the link destination.
Severity is assigned by the caller using the rule registry.

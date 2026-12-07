# sharepoint-cli

Agent-friendly SharePoint Online CLI with JSON output, structured exit codes, and schema introspection.

## Install

### Homebrew

```sh
brew install rvben/tap/sharepoint-cli
```

### From crates.io

```sh
cargo install sharepoint-cli
```

### From PyPI

```sh
pip install sharepoint-cli-rs
# or
uv tool install sharepoint-cli-rs
```

### From source

```sh
git clone https://github.com/rvben/sharepoint-cli
cd sharepoint-cli
cargo install --path .
```

### Nix

With Nix’s `nix-command` and `flakes` features enabled, packages are available
for Linux x64/ARM64 and Apple Silicon macOS:

```sh
nix run github:rvben/sharepoint-cli -- --help
nix build github:rvben/sharepoint-cli
```

Both `Cargo.lock` and `flake.lock` are committed. The package runs the Rust test
suite and checks the installed command and Bash, Fish, and Zsh completions.
Intel Macs are not supported by the pinned nixpkgs; use the other installation
methods above.

For NixOS or Home Manager, add the input to your flake:

```nix
inputs.sharepoint-cli = {
  url = "github:rvben/sharepoint-cli";
  inputs.nixpkgs.follows = "nixpkgs";
};
```

Then add `inputs.sharepoint-cli.packages.${pkgs.stdenv.hostPlatform.system}.default`
to `environment.systemPackages` (NixOS) or `home.packages` (Home Manager).
Pass `inputs` through `specialArgs` for `nixosSystem` or `extraSpecialArgs` for
`homeManagerConfiguration`. The overlay `inputs.sharepoint-cli.overlays.default`
also provides `pkgs.sharepoint-cli` using your package set and Rust toolchain overrides.
Following your own nixpkgs uses its toolchain; it must meet the Rust version
required by `Cargo.toml` and support your platform.

For development:

```sh
nix develop
nix flake check                  # build, Rust tests, installed-command checks
nix fmt -- --check flake.nix nix/*.nix
```

`direnv allow` is optional and requires nix-direnv. The development shell
includes the package's native build dependencies and Rust development tools.
Update Nix inputs deliberately with `nix flake update`, review the lockfile,
and run the checks before committing it.

## Quick start

```sh
# First-time setup: configures tenant + default site, then signs in
sharepoint init

# Or sign in to an already-configured profile
sharepoint auth login

# List sites: followed sites (graph backend) or all sites via search (rest backend)
sharepoint sites list

# List libraries in a site
sharepoint drives list <site>

# Browse a library
sharepoint files ls <site>:<library>/

# Stat / download / search
sharepoint files stat   <site>:<library>/path/to/file
sharepoint files download <site>:<library>/path/to/file --path ./out.bin
sharepoint files find   <site>:<library>/ --name '*.pdf'
sharepoint doctor

# Browse and download interactively
sharepoint tui
```

A `<library>` is its title, as `drives list` shows it, or the name in its URL:
the `Documents` library usually lives at `Shared Documents`, so a link copied
from the browser works too. A link works from any site: one under `/sites/` or
`/teams/`, a OneDrive under `/personal/`, the tenant's root site, or a subsite
of any of them, such as
`https://contoso.sharepoint.com/sites/Marketing/Regional/Shared%20Documents/plan.pptx`.
The path's segments are matched against the libraries of the site reached so
far, and a segment that names no library is looked up as a subsite.

With a signed-in REST profile for the link's host, `files stat` and
`files download` also accept HTTPS sharing links with paths such as
`/:v:/g/personal/…`, `/:w:/g/sites/…`, and `/:x:/g/sites/…`.
Keep the query string when copying the link. The commands use the signed-in
account's access. Sharing-link metadata can omit some site and drive details.

`files download` also accepts the exact Teams transcript content URL. For
example, using a REST profile for `contoso-my.sharepoint.com`:

```sh
sharepoint files download "$TRANSCRIPT_URL" --path -
```

Set `TRANSCRIPT_URL` to the URL provided by Teams, with a path ending in
`/_api/v2.1/drives/<drive-id>/items/<item-id>/versions/current/media/transcripts/<transcript-id>/content`.
Use the content URL without a query string or fragment. The signed-in account
needs permission to download the transcript. With no
`--path`, the download is saved as `transcript.vtt`. Use a recording's sharing
link to download the recording itself.

The WebVTT form has no speaker names. `--format json` downloads the stored
JSON document instead, unchanged: its `entries` carry `speakerDisplayName`,
`text`, `startOffset` and `endOffset`. With no `--path` it is saved as
`transcript.json`.

```sh
sharepoint files download "$TRANSCRIPT_URL" --format json --path -
```

Some tenants refuse these requests from a browser session alone. When the
session is refused, the CLI asks the site for an app token for the signed-in
account and repeats the request with it. A recording marked view-only can be
read by `files stat` but not downloaded.

For a 403 from a sharing-link or transcript request, stderr includes a
recognized SharePoint error code and a request ID when the response provides
them, and says when no app token could be obtained or the download itself was
refused. Keep the UTC time and request ID so your SharePoint administrator can
investigate the denial. If access differs between the CLI and the browser,
compare an owned recording and a shared recording using the same account.
Check both the sharing link and the transcript for each recording.

For a manual export, open the meeting recap in Teams and use the Transcript
download option when it is available.
[Teams transcript download instructions](https://support.microsoft.com/en-us/teams/meetings/start-stop-and-download-live-transcripts-in-microsoft-teams-meetings)

For automation, the Graph endpoint takes Graph meeting and transcript IDs and
requires transcript permissions such as the delegated scope
`OnlineMeetingTranscript.Read.All`.
[Microsoft Graph transcript API](https://learn.microsoft.com/en-us/graph/api/calltranscript-get?view=graph-rest-1.0)

For a headless or staged setup, provide the tenant and public-client application
ID explicitly and defer sign-in:

```sh
sharepoint init --tenant contoso.onmicrosoft.com \
  --client-id 00000000-0000-0000-0000-000000000000 \
  --default-site Marketing --read-only --no-login
sharepoint auth login
```

Interactive setup reuses existing profile values as defaults. Non-interactive
setup never reads prompts from piped stdin; missing values produce an actionable
input error instead.

## Interactive browser

Run `sharepoint tui` in a terminal to browse sites, libraries, folders and
files with the active profile, backend and sign-in. It starts at the default
site's libraries, or at the site list when no default site is set. Give it a
site, library or file path reference to start somewhere else: a site opens
its libraries, a library or folder opens its contents, and a file opens its
folder with the file selected.

```sh
sharepoint tui
sharepoint tui Marketing:Documents/Plans
sharepoint tui 'https://contoso.sharepoint.com/sites/Marketing/Shared%20Documents/report.pdf'
```

At wider terminal sizes the details of the selected row appear beside the
list: size, dates, path, web address and a reference the other commands
accept.

| Key | Action |
|-----|--------|
| `j` / `k`, arrows, `g` / `G` | Move through the list |
| `Enter`, `Esc` | Open a site, library or folder (file details on a file), or go back |
| `/` | Search sites, or files under the open folder |
| `f`, `n`, `r`, `b` | Filter loaded rows, load more, refresh (after an error, retry what failed), back to sites |
| `d` | Download the selected file |
| `o` | Open the selected site or file in the browser |
| `y` | Copy a reference for the selected row |
| `?`, `q` | Show keyboard help (↑/↓ scroll it in a short terminal) or quit (while a download runs, `y` confirms) |

Downloads ask for a destination, prefilled with the file name; a relative path
is taken from the directory you started in and `~/` from your home directory.
They never replace an existing file, and stage the transfer beside the
destination so a cancelled download leaves nothing behind. `y` copies through
the terminal's clipboard support (OSC 52) and also shows the whole reference
in a panel you can select from (↑/↓ scroll it when it is taller than the
terminal), since some terminals ignore it. Where the panel wraps it, `p` prints
it on a line of its own outside the browser, where a selection takes it whole;
any key returns. A search result the service returns without its
folder opens in the browser but cannot be downloaded or referenced. The browser
only reads from SharePoint and requires a terminal, with no JSON output; scripts
should use the regular commands.

## Output

- Human output on stdout, status messages on stderr.
- `--json` (or non-TTY stdout) emits machine-readable JSON on stdout.
- `--quiet` suppresses status messages.
- `--no-color` and the standard `NO_COLOR` environment variable disable ANSI output.
- Errors go to stderr; JSON errors have the shape
  `{"error":{"kind":"not_found","message":"…","exit_code":4}}`.
  `--quiet` keeps errors visible. Exit codes are 0 (success), 1 (transport/local
  failure), 2 (invalid input/read-only), 3 (authentication/access denied),
  4 (not found), 5 (API failure), 6 (rate limit), and 7 (conflict).
  For exit code 3, use the JSON kind to distinguish `auth` (sign-in or token
  failure) from `permission_denied` (HTTP 403). For a 403, check the account's
  access and applicable policies.

List responses contain `items`, `total`, and an opaque `next` cursor. Pass a
non-null cursor back with `--page` to the command, reference, query and name
filter that returned it: a cursor resumes only that listing, and any other
refuses it as invalid input. Stop when `next` is null. `--limit` must be
positive and sets an upper bound; `sites list` can return fewer items when a
server page ends first. Use `--all` for sites, drives, file listings,
and search to fetch all remaining pages. `files ls --recursive` returns the
complete tree and cannot be combined with pagination flags.
`total` is the size of the complete collection, never the size of the page.
For sites and `files find` it is known only when one response holds every
item (no incoming `--page`, null `next`), and is `null` otherwise. For REST
`files ls` it is always the folder's item count; for Graph `files ls` it is
`null` while more pages remain. For drives and Graph cached accounts it counts
the complete collection before limiting.
`files find` searches the referenced folder and its subfolders; reference the
library root to search the whole library. With `--name`, it keeps reading
search pages until `--limit` matches are found or the results run out.
Graph `auth status` supports `--limit` and `--page`; REST status describes a
single host session and rejects `--page`.

Downloads use `--path FILE`, with parent directories created as needed. A
completed transfer replaces an existing destination only with `--overwrite`;
transfer errors leave the destination file unchanged and remove their staging
file. Parent directories created for a download remain. Abrupt process termination
can leave a `.sharepoint-download-*` staging file beside the destination.
`--overwrite` replaces the file entry (including a symlink), rather than writing
through it; existing metadata and hard links are not preserved. On Unix,
downloaded files are private to their owner.
Without `--overwrite`, a file created during the transfer is also protected.
`--path -` writes raw file bytes to stdout, including in JSON mode; stream
failures can leave partial bytes on stdout, with the error on stderr.
The legacy `--output FILE` and `-o FILE` aliases work **after** `files download`.
Put the global `--output json|text|auto` **before** `files download`, and prefer
`--path` for an unambiguous destination.

Suite-level discovery is available without guessing: use `sharepoint doctor --offline`, `sharepoint schema --command 'files stat'`, `sharepoint config show`, and `sharepoint completions <shell>`.

Authentication and profile management follow the same suite-wide commands:

```sh
sharepoint auth status
sharepoint auth status --offline
sharepoint profile list
sharepoint profile use work
sharepoint profile remove old --yes
sharepoint config path
```

## Configuration

Run `sharepoint config path` to print the resolved config location. By default,
configuration and cached credentials use the native directories for your OS:

| OS | Configuration | Cached credentials |
| --- | --- | --- |
| Linux | `~/.config/sharepoint/` | `~/.cache/sharepoint/` |
| macOS | `~/Library/Application Support/sharepoint/` | `~/Library/Caches/sharepoint/` |
| Windows | `%APPDATA%\sharepoint\` | `%LOCALAPPDATA%\sharepoint\` |

Set `XDG_CONFIG_HOME` or `XDG_CACHE_HOME` to an absolute directory to override
these defaults on any OS. The CLI adds the `sharepoint` subdirectory. Empty or
relative overrides are ignored. Config is saved as `config.toml`; cached Graph
tokens and REST sessions use `tokens.json` and `sessions.json`, respectively.

For the default **Graph backend**, supply two things before signing in:

- A **tenant** (your Microsoft 365 domain or tenant GUID).
- A **client_id** for an Entra public-client app you've registered. The app needs the device-code flow enabled and delegated `Files.Read.All`, `Sites.Read.All`, and `offline_access` scopes. `sharepoint init` walks you through saving both into the active profile.

The **REST backend** needs a SharePoint host and browser sign-in, with no tenant
or client ID. See [browser-session setup](#without-microsoft-graph-browser-session).

Environment overrides (`sharepoint schema` lists the same set under
`x-environment`):

- `SHAREPOINT_PROFILE`: active profile name
- `SHAREPOINT_TENANT_ID`: tenant override
- `SHAREPOINT_CLIENT_ID`: Entra application (client) ID, **required** for the `graph` backend
- `SHAREPOINT_DEFAULT_SITE`: site that references without one resolve against, overriding the profile's `default_site`
- `SHAREPOINT_READ_ONLY`: block operations that change SharePoint content when `1`, `true`, `yes` or `on`
- `SHAREPOINT_BACKEND`: `graph` (default) or `rest`
- `SHAREPOINT_HOST`: SharePoint host for the `rest` backend, e.g. `contoso.sharepoint.com`
- `SHAREPOINT_COOKIE`: session cookie header for the `rest` backend; skips the stored browser session
- `SHAREPOINT_BROWSER`: browser executable that `auth login` launches for the `rest` backend
- `SHAREPOINT_BROWSER_PROFILE`: browser profile directory `auth login` keeps between sign-ins, so single sign-on carries over (see [reusing a sign-in](#reusing-a-sign-in))
- `SHAREPOINT_ACCESS_TOKEN`: Graph access token used as is, without refresh (for CI)
- `SHAREPOINT_REFRESH_TOKEN`: Graph refresh token that signs in when no cached token is valid (for CI)
- `SHAREPOINT_DEBUG_HTTP`: include the response body in Graph error messages when `1`, `true`, `yes` or `on`

## Without Microsoft Graph (browser session)

If you can't register an Entra app or get Graph consent, use the `rest`
backend. It signs in through a real browser and calls the SharePoint REST API
(`/_api`) with your session cookies. No tenant or client ID is needed.

```toml
# Add to the file printed by `sharepoint config path`
[profile.work]
backend = "rest"
sharepoint_host = "contoso.sharepoint.com"
```

```sh
sharepoint --profile work auth login     # opens Edge/Chrome/Chromium; finish SSO
sharepoint --profile work auth status
sharepoint --profile work sites list
sharepoint --profile work files ls https://contoso.sharepoint.com/sites/Marketing/Documents/
sharepoint --profile work doctor
```

- `auth login` needs a Chromium-based browser (Edge, Chrome, Chromium or Brave).
  It launches it with a throwaway profile (or the one in
  `SHAREPOINT_BROWSER_PROFILE`, see [reusing a sign-in](#reusing-a-sign-in)),
  waits up to five minutes for you to finish signing in, then closes it. Set `SHAREPOINT_BROWSER` to pick one
  explicitly.
- A snap-packaged Chromium (the default `chromium` on Ubuntu) is confined to
  its own `/tmp` and home directory, which the throwaway profile and a kept
  one may lie outside of. If sign-in fails with it, point
  `SHAREPOINT_BROWSER` at a non-snap Chrome, Chromium or Edge instead.
- The session is stored per host in `sessions.json` in the cache directory
  above, with mode 0600 on Unix. When it expires, run
  `sharepoint auth login` again; `sharepoint auth logout` removes it.
- OneDrive lives on its own host (`contoso-my.sharepoint.com`), so it needs
  its own profile and `auth login`:
  `SHAREPOINT_HOST=contoso-my.sharepoint.com sharepoint drives list https://contoso-my.sharepoint.com/personal/jane_contoso_com`
  lists its `Documents` library with `drive_type` `business`, as Graph does.
- `sites list` without a query returns all sites visible to you via search
  (the `graph` backend returns followed sites).
- `files stat` has no `download_url` on this backend.
- Tenants that require a compliant or managed device may block sign-in from a
  fresh browser profile.
- For CI, pass `SHAREPOINT_COOKIE="FedAuth=…; rtFa=…"` instead of signing in.

### Reusing a sign-in

By default every `auth login` starts from an empty browser profile, so you go
through password and MFA each time. Set `SHAREPOINT_BROWSER_PROFILE` to a
directory and `auth login` keeps that profile instead. Once you are signed in
to Microsoft there, later sign-ins finish on their own, also for other hosts
and for other tools that use the same profile directory.

```sh
export SHAREPOINT_BROWSER_PROFILE="$HOME/.local/share/sso-browser"
sharepoint auth login    # first time: password and MFA; answer Yes to "Stay signed in?"
sharepoint auth login    # later: no prompts while the Microsoft session lasts
```

- Answer **Yes** to "Stay signed in?", so Microsoft stores a persistent
  sign-in cookie. A session-only sign-in is not guaranteed to survive the
  browser closing. How long a sign-in lasts is up to your organization's
  sign-in policy.
- Use a directory of its own, not your browser's everyday profile: current
  Chrome and Edge refuse the DevTools connection `auth login` needs on their
  default profile, and sharing it with your everyday browser would also mean
  only one of them can run at a time.
- The directory holds your Microsoft sign-in, so treat it like a password.
  `auth login` creates it with mode 0700 and, on Linux and macOS, refuses one
  owned by another user or one that other users can open. Access control
  lists are not checked; on Windows the directory keeps the permissions it
  inherits, which in your user profile are normally private to you.
- On Linux and macOS, `auth login` talks to the browser over a pipe only the
  two of them hold, so no other program can reach the sign-in. On Windows the
  browser's DevTools port listens on 127.0.0.1 while `auth login` runs, with or
  without a kept profile; on a machine shared with other users, any local
  account can connect to it during that time and read the browser's cookies,
  so sign in there only on a machine you trust.
- Use the same browser for every tool that shares the directory (set
  `SHAREPOINT_BROWSER`). Chrome and Edge encrypt cookies differently, so a
  profile written by one is not signed in for the other.
- Only one browser can use a profile at a time. If another window has it
  open, `auth login` says so before starting a browser; close that window and
  try again. A lock left behind by a browser that crashed is ignored.

## License

MIT

## Testing

Run `make test-simulator` for repeatable local REST smoke tests with dummy data,
or `make simulator` to explore the fixtures interactively. No tenant or login is
needed. See [the testing guide](docs/testing.md) for scenarios, custom fixtures,
and live SharePoint/OneDrive testing.

## Releasing

Vership owns versioning, changelog generation, release commits, and tags. See
[the release runbook](docs/releases.md) for the verified workflow and recovery policy.

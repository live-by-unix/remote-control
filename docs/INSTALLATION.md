# Installation

## Requirements

- A supported OS/architecture (see the table in the
  [README](../README.md#supported-platforms)).
- **Devin CLI** installed and authenticated. Verify with `devin auth status`.
  Remote-Control locates the binary automatically; override with the
  `DEVIN_CLI` environment variable if needed.
- Rust 1.85+ only if building from source.

## Prebuilt binaries

1. Download the archive matching your platform from
   [Releases](https://github.com/live-by-unix/remote-control/releases/latest).
2. Extract it:

   ```sh
   # macOS / Linux
   tar xzf remote-control-<target>.tar.gz
   # Windows
   tar xf remote-control-<target>.zip   # or Expand-Archive
   ```

3. Verify checksums (recommended):

   ```sh
   shasum -a 256 -c SHA256SUMS.txt --ignore-missing
   # Windows: certutil -hashfile remote-control.exe SHA256
   ```

4. Install:

   ```sh
   ./remote-control install
   ```

   `install` will:
   - detect your OS/architecture and locate the `devin` binary,
   - create the data directory (`~/.local/share/remote-control/` on
     macOS/Linux, `%LOCALAPPDATA%\remote-control\` on Windows) and config
     directory (`~/.config/remote-control/`),
   - initialize the SQLite database (migrations run automatically),
   - install a user-level background service:
     - **macOS**: `~/Library/LaunchAgents/com.remote-control.server.plist`
     - **Linux**: `~/.config/systemd/user/remote-control.service`
     - **Windows**: instructions are printed for a Scheduled Task /
       startup-folder entry (no admin required)
   - start the service.

5. Open `http://127.0.0.1:8787` in a browser and complete the first-run
   setup wizard to create the administrator account.

## From source

```sh
git clone https://github.com/live-by-unix/remote-control.git
cd remote-control
cargo build --release --locked
./target/release/remote-control install
```

## Manual / foreground mode

To run without installing a service:

```sh
remote-control serve            # foreground, default 127.0.0.1:8787
remote-control serve --port 9000 --host 0.0.0.0
```

The first visit to `/` redirects to the setup wizard when no admin account
exists.

## Verifying the install

```sh
remote-control status    # is the service running? which port?
remote-control doctor    # devin binary, auth, database, paths
```

`doctor` reports problems with clear remediation steps.

## Updating

```sh
remote-control update    # prints latest-release instructions
```

For source installs: `git pull && cargo build --release`, then
`remote-control restart`.

## Uninstalling

```sh
remote-control uninstall          # removes the service, keeps your data
remote-control uninstall --purge  # also deletes the database and config
```

Your Devin CLI installation and config files are never touched.

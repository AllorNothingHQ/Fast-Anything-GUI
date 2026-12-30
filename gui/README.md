# Fast Anything GUI

A graphical interface for [Fast Anything](https://github.com/EL4CTEO/fast-anything), written in Rust.
This folder is the only addition of this fork. The engine and CLI are the upstream code, unchanged:
the GUI builds the same command you would type and runs the real CLI in a pseudo-terminal.

- Every command and flag, with forms made from the CLI's own `--help --json`.
- Live progress, Stop (Ctrl+C), the keyboard menu, and a box for any typed command.
- `apply` shows the diff first. Commands that run project code ask before they start.
- A web interface (`web/`) and a native desktop window (`desktop/`) on a shared core (`core/`).

## Build

You need Node 24.14 or newer, Git, Rust 1.100 or newer and a native linker.
First build Fast Anything itself, from the repository root:

```sh
npm ci
npm run build
```

### Desktop window

```sh
cargo run --release --manifest-path gui/Cargo.toml -p fast-anything-desktop -- path/to/project
```

It runs as your own user on your own machine, so it has no sign-in.
On Linux (and Raspberry Pi desktop) install `libxkbcommon-dev`, `libwayland-dev` and `libgtk-3-dev`.

### Web interface

The web interface uses a private sign-in module, so this build needs access to it:

```sh
sh gui/fetch-signin.sh
cargo run --release --manifest-path gui/web/Cargo.toml
```

Open <http://127.0.0.1:8177>. The first start prints a one-time setup code; use it to set your
password. `fast-anything-web reset-password` clears the password.

| Setting | Meaning | Default |
| --- | --- | --- |
| `FA_GUI_BIND` | Address and port | `127.0.0.1:8177` |
| `FA_GUI_DATA` | Where the account is stored | your config folder |
| `FA_GUI_ROOT` | Folder the project picker starts in | current folder |
| `AUTH_USERNAME` | Account name | `admin` |
| `TRUSTED_PROXIES` | Reverse proxies to trust | none |
| `CORS_ORIGINS` | Extra origins allowed to send requests | none |
| `FAST_ANYTHING_CLI` | Path to `dist/cli.js` | found next to the program |

### Docker (Unraid, Raspberry Pi)

```sh
docker run -d --name fast-anything-gui -p 8177:8177 \
  -v /path/to/data:/data -v /path/to/projects:/projects allornothing/fast-anything-gui
```

The setup code is in `docker logs fast-anything-gui`. The image has Node, Git, Python and Rust.
Workloads in other languages need their toolchain, which the image does not include.

**Anyone who can sign in can run programs inside the container.** Keep it on your local network.
Do not publish it to the internet.

## Tests

```sh
cargo test --manifest-path gui/Cargo.toml
cargo test --manifest-path gui/web/Cargo.toml
```

# pearl-clipboard

The system clipboard and terminal copy mechanics shared by the PEARL family.

- `Clipboard` trait: read a picture, read text, write text
- `SystemClipboard`: the platform implementation on macOS, Linux and Windows
- `ClipboardPicture` / `ClipboardMime`: words and picture payloads without an
  image-decoding dependency
- `osc52` / `base64`: the terminal clipboard escape used for copy-out

The crate has no PEARL-family dependencies: a host injects a `Clipboard`, and a
story installs fixed bytes instead of touching the machine's clipboard.

Part of the [PEARL](https://github.com/OverbearingPearl/pearl-agent) family.

## In the family

- **Built on:** nothing from PEARL.
- **Used by:** `pearl-agent`, `pearl-keys-playground`, `pearl-ui`.

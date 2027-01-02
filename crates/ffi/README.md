# Unclutter native interface

Build the DLL with `cargo build --locked -p unclutter-ffi` on Windows. The C ABI uses the C calling convention and is declared in [unclutter.h](unclutter.h). Run requests synchronously on a worker and serialize them for each database.

Check `unclutter_abi_version()` before making the first request. ABI 1 accepts up to 1 MiB of UTF-8 JSON, with an envelope such as `{"version":1,"command":{"type":"protocol_info"}}`. Replies contain `version`, `ok`, and either `result` or `error` with a code and message. The caller owns the input for the duration of the call. Copy the reply using its byte length and release it with `unclutter_buffer_free` exactly once.

| Command type | Payload in addition to `type` | Result |
| --- | --- | --- |
| `protocol_info` | | ABI version and request size limit |
| `known_folders` | | Windows Downloads and Screenshots, each with a native path or HRESULT |
| `scan_review` | `database_path` | Windows review rows from enabled folders, age threshold, and partial scan diagnostics |
| `get_settings` | `database_path` | Review and keep durations in days |
| `save_settings` | `database_path`, `review_days`, `keep_days` | null |
| `list_folders` | `database_path` | Saved Windows folders with locators, optional labels, and enabled flags |
| `set_folder_enabled` | `database_path`, `path_utf16`, `enabled` | null |
| `remove_folder` | `database_path`, `path_utf16` | null |

Supply an absolute database path in an existing per-user application directory. Folder locators are arrays of UTF-16 code units and round-trip without using display text. The folder discovery command returns suggestions for the current Windows user. Add each suggestion explicitly via `set_folder_enabled` if the user chooses it.

The scan returns `files` (filename and display folder), `enabled_folders`, `review_days`, `skipped_entries`, and `issues`. Each issue identifies the folder and includes a message and a count of failed entries when available. Windows identity keys stay inside the Rust scanner and state layer.

# wgpu-core 30.0.1, patched for Flare

This is wgpu-core 30.0.1 as published on crates.io (MIT OR Apache-2.0, see the two licence files), used through
`[patch.crates-io]` in the workspace `Cargo.toml`. Only `src/`, `build.rs`, the licences and `Cargo.toml` are kept. The
first commit of this folder is the published source, so the diff after it is the patch. Em-dashes in three comments were
replaced (the repository's no-em-dash rule).

The version must be one that `wgpu` takes. When an update of `wgpu` moves it, cargo says that the patch is not used, and
the panic is back: take the new version here too.

## Change 1: a write to the queue of a lost device is no panic (regression rule 1824)

wgpu keeps a command list of its own for uploads (`PendingWrites`). The first upload after a submit opens it, and
`PendingWrites::activate` unwrapped the answer. On a device that Windows took away Direct3D 12 refuses to open a list.
`Queue::write_texture` opens it before it makes anything else on the device, so an upload was the first call to meet the
loss, and Flare ended (2026-12-29, a driver reset in the middle of a frame).

- `src/device/queue.rs`, `PendingWrites::activate`: a lost device is an error (`DeviceError::Lost`), told to the device as
  every other lost call tells it, so the device-lost callback runs. Its callers pass it on: they all return an error type
  that has it. wgpu gives a lost device to no error handler, so the call does nothing. Any other error still panics.
- `src/device/queue.rs`, `PendingWrites::pre_submit`: `is_recording` goes to false before the list is closed and not
  after. When closing failed it stayed true, and `Buffer::unmap` of a buffer that was born mapped, which does not ask
  whether the device is valid, then wrote to a list that was gone (an `unwrap` in wgpu-hal's `command.rs`).
  Found by reading. No test reaches it: `RemoveDevice` lets a list be closed, and only a real reset might not.
- `src/resource.rs`, `Buffer::unmap_inner`: passes the error on.

## Change 2: a lost device gives a lost surface (regression rule 1824)

`src/present.rs`, `Surface::get_current_texture`: when wgpu knows already that the device is lost, the answer on Windows
is `Status::Lost`. Upstream returns an error, which `wgpu` turns into the status "validation". Slint ends its event loop at
that word, and Flare with it. At "lost" it sizes the surface (which does nothing on a lost device), asks once more and
skips the frame, and `gpu_recovery` holds the next one. wgpu can notice the loss between Flare's look at the device and
this call: `gpu_pace` flushes the uploads there, and the device panel's thread submits at any time. Not on macOS: Flare has
no recovery there, so the window would stand still without a word.

Both are held by `crates/flare-render/tests/wgpu_device_loss.rs` (Windows; it fails against the published crate). wgpu's
main branch had the line of change 1 on 2026-12-29. Drop this copy when both are gone there (run that test against the
published crate).

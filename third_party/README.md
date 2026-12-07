# Patched dependencies

Copies of open-source crates with small fixes Ember Code needs. Each keeps its license file. They
replace the crates.io versions through `[patch.crates-io]` in the root `Cargo.toml` and are left out of
the workspace, so `cargo fmt`/`clippy` don't touch them. To update one, copy the new release over it
and apply the patch again (search for "Ember Code patch").

## alacritty_terminal 0.26.0 (Apache-2.0)
Upstream: https://github.com/alacritty/alacritty (`alacritty_terminal/`), unchanged except for
`src/event_loop.rs`:

- `drain_after_exit`: when the child exits, keep reading the PTY until it has been quiet for 150 ms
  (at most 1 s), instead of a single read. Windows' ConPTY renders the console to the output pipe
  asynchronously, so a program that prints several lines and exits at once (`cmd /c "echo a & echo b"`)
  showed only its first line. `pty_read` returns the number of bytes processed so the drain can tell
  when output stops.

- `pty_read`: when a read fails (EIO on Linux once the child has exited), first parse the bytes
  already read. They were waiting in the buffer because the terminal lock was busy (the UI drawing),
  and were dropped, so a program's last output could go missing.

Regression tests: `ember-terminal`'s `output_printed_just_before_exit_is_kept` and
`output_read_while_the_screen_is_busy_is_kept_after_exit`.

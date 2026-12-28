# codex-jev-compaction

An independent fork of [OpenAI Codex CLI 0.180.0](https://github.com/openai/codex/tree/rust-v0.180.0) that integrates [Fast Jev](https://github.com/tylerbuilds/fast-jev-compaction-codex) directly into Codex’s active conversation history.

When Codex reaches its automatic compaction threshold or you run `/compact`, this fork first tries to free space by pruning old tool calls and results. If that frees enough space, Codex continues with the retained messages verbatim and skips the summary request.

**Privacy:** Fast Jev sends conversation text and tool inputs to TypeSafe for scoring. These can include code, commands, paths, and sensitive information. The scorer receives size and status notes for tool results. Full tool outputs stay in the local compaction process. Use this fork only with conversations you can share with TypeSafe.

## What changes

- Fast Jev protects the first and six most recent messages in the transcript it scores. It can keep a tool call and result, shorten the result, or remove both.
- Codex applies those decisions to its native history, saves a checkpoint, and recalculates token usage for the next request.
- Standard Codex compaction remains available if scoring fails, takes longer than 30 seconds, or leaves too much history to fit.

The fork uses Codex’s existing triggers. It adds no separate 70% threshold and does not change your context window. Local interactive sessions, including `codex-jev resume` and `codex-jev fork`, run the embedded Fast Jev runtime automatically. A running stock daemon cannot silently take over their compaction. Explicit remote connections use the selected server's compaction behavior.

Other clients that use the shared Codex daemon need a Fast Jev build installed on that daemon. For a complete packaged build, `codex-jev app-server daemon update --from-cli --yes` replaces and pins the shared server. This restarts a running server, affects all its clients, and pauses automatic production updates. Run `codex app-server daemon update` to return to production updates. The standalone Cargo binary below works locally without installing a shared daemon package.

## Build and run on Linux

The default branch is `fast-jev`. Installing the standard Codex npm package will give you upstream Codex. Build this fork from source with Git, Rustup, Cargo, and Node.js. See the [upstream build guide](https://github.com/openai/codex/blob/rust-v0.180.0/docs/install.md) for Codex prerequisites.

The current build expects Node at `/home/linuxbrew/.linuxbrew/bin/node`. If yours is elsewhere, change the executable path in [fast_jev.rs](codex-rs/core/src/fast_jev.rs) before building. Keep the source checkout in place because the binary loads the JavaScript bridge from its build-time path.

```bash
git clone --branch fast-jev https://github.com/greghavens/codex-jev-compaction.git
cd codex-jev-compaction/codex-rs
cargo build --bin codex
mkdir -p "$HOME/.local/bin"
install -m 755 target/debug/codex "$HOME/.local/bin/codex-jev"
```

### TypeSafe credentials

The bridge checks `TYPESAFE_API_KEY` first. On Linux, you can instead store the key in the desktop keyring using Secret Service. The following command prompts for it without putting it in shell history.

```bash
secret-tool store --label='Fast Jev' application codex-jev provider typesafe
```

Start a session with `~/.local/bin/codex-jev`. Use `/compact` to request compaction manually. Short conversations may have no eligible tool calls.

## Verify history replacement

From the repository root, run both integration tests. They use a local model stub and the real TypeSafe API with synthetic conversations. They require Python 3 and a valid key.

```bash
python3 fast-jev/test.py "$HOME/.local/bin/codex-jev" --auto
python3 fast-jev/test.py "$HOME/.local/bin/codex-jev" --manual
```

The tests check the saved Fast Jev checkpoint and the next model request for preserved user messages, intact recent tool pairs, and evidence of pruning.

## Source and licensing

- [Rust history integration](codex-rs/core/src/fast_jev.rs) and [Node.js scoring bridge](fast-jev/bridge.mjs)
- [Upstream Codex README](https://github.com/openai/codex/blob/rust-v0.180.0/README.md) and [Apache 2.0 license](LICENSE)
- [Vendored Fast Jev revision](https://github.com/tylerbuilds/fast-jev-compaction-codex/tree/ed43d27b4f937ea76ea35ba963eca5cb98fc8307) and [MIT license](fast-jev/LICENSE)

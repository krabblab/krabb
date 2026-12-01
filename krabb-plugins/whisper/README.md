# Whisper

Install the released plugin with:

```sh
curl -fsSL https://raw.githubusercontent.com/krabblab/krabb/main/install.sh | sh -s -- whisper
```

Configure `KRABB_WHISPER_COMMAND` with a local Whisper-compatible executable.
By default it receives the audio file as its only argument and prints the text.
`KRABB_WHISPER_ARGS` passes other arguments instead, as a JSON array of strings
in which `{input}` stands for the audio file. For
[whisper.cpp](https://github.com/ggml-org/whisper.cpp) with one of its models:

```sh
cpp=/opt/whisper.cpp
export KRABB_WHISPER_COMMAND="$cpp/build/bin/whisper-cli"
export KRABB_WHISPER_ARGS='["-m", "'"$cpp"'/models/ggml-base.bin", "-nt", "-np", "-f", "{input}"]'
```

The value is JSON, so on Windows write paths with forward slashes, such as
`C:/whisper.cpp/models/ggml-base.bin`.

whisper.cpp reads WAV, MP3, FLAC, and Ogg Vorbis. Voice notes in Opus, such as
Telegram's, need a whisper.cpp build with FFmpeg or a small script that converts
them first. Each run may take up to two minutes and print up to the protocol's
output limit; the arguments are limited to 64 strings of 1 KiB each.

The `transcribe` method accepts a path confined to `KRABB_MEDIA` (defaulting
to `KRABB_HOME/data/media`) and returns normalized text. After a successful
transcription, Krabb removes the raw voice file. No model or native runtime
is bundled into the core.

Conversation-local audio uses the optional `scoped` wrapper. The host supplies the
workspace; Whisper accepts only paths beneath that workspace's `attachments/`,
confined to `KRABB_HOME/worktrees`. Ordinary `transcribe` calls retain the existing
`KRABB_MEDIA` boundary. Retained conversation audio remains available after
transcription; transient installation-cache audio is removed after success.

The host uses `retained` for audio in the plain workspace, supplying `workspace`,
`owner`, and `path`. Whisper checks both the integration's attachment directory and
its file ownership before transcription. Unsupported calls never fall back to a
broader filesystem boundary.

## Development And Verification

```sh
cargo test --locked -p krabb-plugin-whisper
```

Unit tests use small local transcribers for success, empty output, failure,
output limits, argument templates, and path confinement. CI also transcribes a
real recording with whisper.cpp and its tiny English model on Linux, macOS, and
Windows:

```sh
cargo build --locked -p krabb-plugin-whisper
KRABB_WHISPER_PLUGIN="$PWD/target/debug/krabb-plugin-whisper" \
  KRABB_WHISPER_COMMAND=/path/to/whisper-cli \
  KRABB_WHISPER_MODEL=/path/to/ggml-tiny.en-q5_1.bin \
  KRABB_WHISPER_SAMPLE=/path/to/whisper.cpp/samples/jfk.wav \
  python3 krabb-plugins/whisper/tests/functional.py
```

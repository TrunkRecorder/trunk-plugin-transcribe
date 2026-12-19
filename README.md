# Transcribe for Trunk Recorder Pro

Turns the calls [Trunk Recorder Pro](https://github.com/TrunkRecorder/trunk-recorder-pro) records into text, with a
hosted speech-to-text service. You pick the service, the talkgroups, and how many minutes a day to spend. The text is
kept with each call, and passed to your other plugins.

To run the speech recognition on your own computer instead, see **OpenAI-compatible server** below, or the
[Whisper plugin](https://github.com/connorjfarrell/trunk-plugin-whisper).

## What it needs

- **Trunk Recorder Pro v0.7.0 or newer.**
- **An account with one of these services**, and its API key. They charge by the minute of audio:

| Service | Model, unless you choose another | Good to know |
|---|---|---|
| [Deepgram](https://deepgram.com) | `nova-3` | Says when each word was spoken. Words to expect cost extra |
| [OpenAI](https://platform.openai.com) | `gpt-transcribe` | Text only, without times. `whisper-1` has times, but OpenAI shuts it down in February 2027 |
| [Groq](https://groq.com) | `whisper-large-v3-turbo` | Charges at least 10 seconds for each call, however short |
| [AssemblyAI](https://www.assemblyai.com) | `assemblyai-stt-3-7` | Says when each word was spoken. Words to expect cost extra |
| [ElevenLabs](https://elevenlabs.io) | `scribe_v2` | Says when each word was spoken. Words to expect cost extra |
| OpenAI-compatible server | `whisper-1` | Any server with OpenAI's `/v1/audio/transcriptions`: give its address. An API key only if it asks for one |

## Setting it up

1. In **Setup → Plugins**, choose the **Service** and paste your **API key**.
2. Under **Systems** on the same card, turn off the systems you don't want transcribed. They all start on.
3. On a system's own card, pick its **Talkgroups**. Until you do, every talkgroup is transcribed.

Then turn the plugin on. It sends at most 60 minutes of audio a day, unless you change the **Daily limit**.

## Settings

| Setting | |
|---|---|
| **Service**, **API key** | Whose speech-to-text to use, and your key for it. |
| **Model** | Leave it empty for the one in the table above. |
| **Language** | `en`, `es`, `en-US`, … Empty: the service works it out for each call, which short calls make hard. |
| **Words to expect** | Names and jargon the service would otherwise misspell: streets, towns, hospitals, units. |
| **Daily limit, minutes** | The most audio to send in a day, all systems together. 60 unless you change it; `0` is no limit. |
| **Monthly limit, minutes** | The same for a calendar month. `0` (the default) is no limit. |
| **Shortest call, s** | Shorter calls aren't sent: they're mostly a key-up. 1 second unless you change it. |
| **Calls at once** | How many calls to have with the service at a time. For a server of your own, try 1. |
| **Server address** | Only for an OpenAI-compatible server (`http://192.168.1.10:8000/v1`), or a service's regional address. |
| **Extra options** | Anything else the service's API takes, as `name=value`: `numerals=true` for Deepgram, `temperature=0` for OpenAI. One of these replaces the plugin's own of the same name. |

For each system:

| Setting | |
|---|---|
| **Talkgroups** | **Every talkgroup**, **Only some** or **All but some**: numbers, ranges (`1000-1099`) and patterns (`507*`). |
| **This system's daily limit, minutes** | So one busy system doesn't use up the day. The limit for all systems still applies. |
| **This system's words to expect** | Added to those for every system. |

A system can also have its own model, language and extra options, in its shared settings on its card. The service,
its key and its server are one for each copy of the plugin: to use another service for some systems, add another copy
of the plugin. Each copy keeps its own count of the minutes sent, so each has its own limits.

## Limits

The plugin counts the length of the audio it sends, and doesn't send a call that would go past a limit. That call is
marked skipped ("daily limit reached"), and isn't transcribed later. A shorter call that still fits is sent.
The plugin's card shows a warning, and the log a line, saying when the limit starts again.

- A day starts at midnight, by the recorder's clock, and a month on the 1st.
- The count is kept when the recorder restarts. The plugin's card shows it: "Today 12 of 60 min".
- With Groq, a call under 10 seconds counts as 10, as Groq charges for it.
- A call the service refused or never got doesn't count. One sent that got no answer in time does, and counts again
  when it's tried again, as the service may have charged for each.

The limits are the plugin's own count, not your bill. Set a spending limit with the service too, if it has one.

## What it sends where

For each call on the talkgroups you picked, the call's audio, the language and your words to expect go to the service
you chose, and nowhere else. No talkgroup, radio or location goes with it. How long the service keeps the audio, and
whether it learns from it, is in its own terms.

Encrypted calls are never sent. Calls the recorder decrypted with your keys are only sent if you turn on **Share
decrypted calls** for this plugin.

If the service can't be reached, a call is tried again after 10 seconds, 1 minute, 5 minutes and 15 minutes. Calls
still waiting when recording stops are kept for next time. A refused API key, or an account out of credit, isn't
retried: the plugin's card says so.

## Where the text goes

The recorder keeps each transcript with its call: it's shown under the call, and written beside the call's JSON
as a line of `<call>.products.jsonl`. A call where nothing was said has none.

**Other plugins** get each transcript by subscribing to `product.transcript`:

```rust
fn manifest() -> Manifest {
    Manifest { subscribe: vec![Topic::Product(Some("transcript".into()))], ..trunk_recorder_plugin::manifest!() }
}

fn product(&mut self, p: Product) {
    // p.transmission_id and p.call say which call; p.text() is what was said.
}
```

It comes some seconds after the call itself (`call.concluded`), so an uploader that wants both in one upload has to
wait for it. The fields are in
[Plugin events](https://github.com/TrunkRecorder/trunk-recorder-pro/blob/main/docs/developer/plugins/events.md#products):
the text, its language and model, and its segments, each with its times, how sure the service is, and the radio
talking.

## Adding a service

A service with OpenAI's API needs no code: use **OpenAI-compatible server**. For any other, the code is in
[`src/provider/`](src/provider/mod.rs):

1. Write `src/provider/<name>.rs`, with a type that implements `Provider`. It's one function, from a WAV file to what
   was heard. [`deepgram.rs`](src/provider/deepgram.rs) is a service that answers at once;
   [`assemblyai.rs`](src/provider/assemblyai.rs) one that's asked until it's done.
2. Add it to the `Service` enum in [`mod.rs`](src/provider/mod.rs), with its name, address and default model. The
   compiler points out each place.

Settings, talkgroups, limits, retries, error messages and the transcript's way back to the recorder are shared, so
there's nothing to write for those. Test it against a stand-in with `testing::MockServer`, as the others are.

## Building

```sh
cargo build --release
```

Add `target/release/transcribe` with **Add from a file…** on the Plugins page and set it up there. Then try it on calls
you already have (they're sent to the service, and charged for):

```sh
trunk-pro plugin run transcribe ~/TrunkRecorderPro --limit 5
```

## License

GPL-3.0-or-later, like Trunk Recorder.

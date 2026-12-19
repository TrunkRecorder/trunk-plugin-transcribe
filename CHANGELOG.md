# Changelog

## [0.2.1]

- **No system overrides.** **Model**, **Language** and **Extra options** are the copy's alone, as the service and its
  key already were: a system that needs another model or language is another copy of the plugin. A system's
  **Talkgroups**, daily limit and words to expect are unchanged.
- **Calls at once**, **Server address** and **Extra options** are marked as settings few change (`x-advanced`): Trunk
  Recorder Pro's next release folds them under **More**. Shorter hints under **Model**, **Words to expect** and
  **Extra options**.

## [0.2.0]

- **One service for each copy of the plugin.** A system can no longer set its own **Service**, **API key** or
  **Server address**: a system that needs another service is another copy of the plugin (Trunk Recorder Pro's
  plugin copies, trunk-recorder-pro#434). **Model**, **Language** and **Extra options** can still be set for a
  system. Each copy has its own data folder, so its own count of minutes and its own limits.
- Built with the trunk-recorder-plugin SDK 0.24.0. Needs the Trunk Recorder Pro release with plugin copies.

## [0.1.0]

- Transcribes recorded calls with Deepgram, OpenAI, Groq, AssemblyAI, ElevenLabs or any server with OpenAI's API,
  and gives the transcripts to the recorder, which keeps them with their calls and passes them to other plugins.
- Talkgroups picked for each system; limits by day and month for all systems, and by day for each.
  Reaching one is a warning on the plugin's card and a line in the log, with when it starts again.

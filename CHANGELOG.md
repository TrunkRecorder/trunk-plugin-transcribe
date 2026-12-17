# Changelog

## [0.1.0]

- Transcribes recorded calls with Deepgram, OpenAI, Groq, AssemblyAI, ElevenLabs or any server with OpenAI's API,
  and gives the transcripts to the recorder, which keeps them with their calls and passes them to other plugins.
- Talkgroups picked for each system; limits by day and month for all systems, and by day for each.
  Reaching one is a warning on the plugin's card and a line in the log, with when it starts again.

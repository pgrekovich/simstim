# Talk Stats

Adds a **Stats** tab to every call:

- **Talk time**: each speaker's share of the conversation, with word counts.
- **Timeline**: who spoke when. Click it to open the transcript at that moment.
- **Longest monologue**: the longest stretch without a reply. Short
  acknowledgements of up to three words, such as "Yeah, right", do not end it.
- **Questions**: every sentence that ends with a question mark, by speaker.

**Analyze voice** measures the saved recording, on your Mac:

- **Pace**: words per minute of actual speech, without pauses.
- **Intonation**: how much the pitch moves within a line. "Even" is under
  2 semitones, "very lively" 4 or more.
- **Replies in**: the usual pause before answering the other side.
- **Cuts in** and **Interruptions**: starting over someone who had been talking
  for at least a second and then gave way.
- **Liveliest moments**: where someone is much louder and more melodic than
  they usually are in this call.

These describe how people sound, not what they feel. The plugin does not guess
emotions.

## Accuracy

Before the analysis, talk time is an estimate marked "about": a transcript
stores when each line starts, not when it ends. The analysis replaces it with
measured time. Lines the recording does not cover stay estimated.

Everyone on the other side of a call counts as one speaker, "Them", unless you
rename the speaker labels in the transcript. Without headphones the microphone
also hears the other side; the plugin measures that leak and removes it, but
headphones give cleaner numbers.

## Permissions

- `calls:read` for the transcript.
- `audio:read` for **Analyze voice** only. Choose **Enable without audio** to
  use everything else.

There is no network permission, and the plugin changes nothing in your calls.
Results are kept in its own storage for the last 50 analyzed calls.

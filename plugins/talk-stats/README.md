# Talk Stats

Adds a **Stats** tab to every call:

- **Talk time**: each speaker's share of the conversation, with word counts.
- **Timeline**: who spoke when. Click it to open the transcript at that moment.
- **Longest monologue**: the longest stretch without a reply. Short
  acknowledgements of up to three words, such as "Yeah, right", do not end it.
- **Questions**: every sentence that ends with a question mark, by speaker.

Talk time is an estimate. A transcript stores when each line starts, not when
it ends, so the plugin uses the gap to the next line, limited to a plausible
speaking speed for the length of the text. Word and question counts are exact
for the transcript as written.

Everyone on the other side of a call counts as one speaker, "Them", unless you
rename the speaker labels in the transcript.

Runs completely offline, needs only read access to calls and changes nothing.

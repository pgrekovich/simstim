# Share as Gist

Publishes a call's summary or transcript as a secret GitHub gist and gives you
the link.

**Secret gists are unlisted, not private: anyone who has the link can read
them.** Nothing is sent until you choose to share a call.

## Setup

1. [Create a GitHub token](https://github.com/settings/tokens/new?scopes=gist&description=Simstim)
   with only the `gist` scope. A fine-grained token with the **Gists: write**
   permission also works.
2. Paste it into **Settings > Plugins > Share as Gist > Configure**. It is saved
   in macOS Keychain.

## Use

- **Side panel (`Share as Gist`)**: share the summary or the transcript, then
  copy, open, update or delete its gist.
- **Call menu**: **Share summary as secret gist** and **Share transcript as
  secret gist** copy the link, or open the gist in your browser if macOS does
  not allow the copy.

Sharing again updates the same gist, so links you already sent keep working.
GitHub keeps earlier revisions of a gist; delete the gist to remove them all.

## What is sent

The call's title, date and the part you chose, to `api.github.com` only. Your
notes, the people list and audio are never sent. The summary is sent as written,
including any open loops in it.

The link is saved in the call's frontmatter as `gist_summary` or
`gist_transcript`. Deleting the call file does not delete its gists.

## Unreleased

### New
- ★ Movo makes summaries of recorded conversations: the main points, decisions, tasks and open questions. Click a point to see its place in the conversation. You can correct, add and delete points, and after making a summary again compare the old one with the new. They are made by a service you connect in «Models» with your own key (OpenAI, Google, OpenRouter or Claude; the service may charge for it), or by your own server, for example LM Studio or Ollama on this computer. Only the text is sent, the audio stays on your computer; before the first text goes to a service or to a server that may pass it on, Movo asks you.
- Movo asks about words in a recording it is not sure of when they come up several times or sound like a word from «Replacements». Say once what is right: Movo corrects it in the recording and writes it that way from then on. Other doubtful words are underlined: click one to correct it, or a corrected one to put it back. Works for recordings processed with the Parakeet UK model; process older ones again. The questions can be turned off in «Replacements».
- Movo can add emoji that fit the mood to your dictation: after sentences or at the end of the text. Their model (289 MB) is downloaded in «Models», and you turn them on in «Text». The button in the indicator and the tray menu switch them off quickly. While emoji are on, Movo takes about 320 MB more memory.
- Movo can remember what you dictate: the last text stays on the clipboard for Ctrl+V in place of what you copied before, and the last five can be copied again in «Dictations» until Movo closes. Turn it on there, with the clock button in the indicator or in the tray menu.
- While you dictate, Movo can turn down or pause music, videos and other sound, then put everything back as it was. Choose which in «Microphone». Calls are left alone.
- Recordings, models and saved dictations can be kept in another folder or on another disk: «System» → «Where the data is kept». Movo moves them there itself and restarts.
- Settings are saved as you change them; there is no «Save» button any more. The recording settings open right over the list of recordings.
- The settings for the first letter, the end of the text and the space are in plain view when «Fit the text to the field» is off. The «What's new» window shows the text of every version at once.

### Fixed
- «Update and restart» pressed while Movo makes a summary, processes a recording or moves its data is no longer lost: Movo updates as soon as it finishes.
- An extra icon no longer appears on the taskbar while recording.
- With the Parakeet UK model, conversations are recognized in long stretches instead of phrase by phrase: fewer torn and made-up words.
- With «Remove echo from the speakers» off, Movo no longer splits what you said where the other person cut in.

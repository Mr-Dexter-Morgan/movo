# What's new in Movo

<!-- Generated from changelog/ by ~/.claude/tools/changelog: write new items in changelog/unreleased.md. -->

## 1.5.0 — 2026-12-20

### New
- You can listen to a recording right on its page, if its audio was kept. The player under the text shows who speaks when, the line you hear is marked and the text follows it. Click a line to play from there. You can skip by line or by 10 seconds and change the speed.
- After «Process again», Movo shows the old and the new text with the changes marked. Keep either one, or take only the changes you want.
- The new «People» section keeps the people from your conversations. Click a speaker in a recording and say who it is; next time, choose them from the list. Put people into categories such as work and home, and show only the recordings of the people and categories you choose.
- The new «Replacements» section is for words Movo keeps getting wrong: list what it hears and how to write it. Replacements work in dictation and in new recordings. To add a word from a recording, point at its line, click the pencil and choose the word.
- The new «Agents» section lets AI agents on your PC, such as Claude Code, find and read the recordings you open to them, and name them if you allow it. Access is off until you turn it on. Agents can't get the audio or delete anything. If an agent works in the cloud, the text it reads goes to its server.
- Click the tray icon to open your recordings. The icon's menu now has «Open Movo».
- Click a Movo notification to open what it is about: a recording, the list of recordings or the settings.
- Every section uses the whole window when it is maximized, and the menu is split into groups.
- The recording settings have a switch, «Remove echo from the speakers». If you use headphones, you can turn it off.
- If nobody is heard for 3 minutes while a conversation is recorded, Movo asks whether it is over. It keeps recording until you answer.

### Fixed
- Movo notices the start and the end of a call sooner. The recording stops a few seconds after the call ends, also when you started it yourself while calling.
- The Movo window changes its accent colour together with Windows while it is open.

## 1.4.0 — 2026-12-16

### New
- You can see how the processing of a recording is going: the percentage, about how much time is left, and how many recordings are waiting.
- «Recordings» now has a search by name, speaker and the text of conversations. In the open recording the places found are marked and you can move between them. Ctrl+F takes you to the search.
- You can give a recording a name of your own: click the pencil beside its name. The name stays after the recording is processed again and is offered as the file name when you save the text.
- The «…» menu of a recording has «Details»: how long processing took, which model recognized the text, how many voices it has and how much space the audio takes. Older recordings show only what is known about them.
- The Movo window can be resized and maximized. It opens where you closed it, at the same size.
- «System» has separate switches for checking for updates and for installing them: Movo can just tell you about a new version and leave it to you when to install it.

### Fixed
- «Stop processing» works at once. On a long conversation it used to take over a minute.
- Long recordings are processed a little faster.

## 1.3.0 — 2026-12-16

### New
- There is a new «Models» section. From it you can download Parakeet UK, a model that recognizes Ukrainian conversations more accurately. It takes 640 MB on disk and 1–2 GB of memory while a recording is processed. The download starts only when you click, can be cancelled, and goes on from where it stopped if the connection breaks. To have it write the text of your recordings, press «Use for recordings» and «Save». Dictation still uses the built-in model.
- Conversations are still recognized on your PC: only the model itself comes from the internet, and recordings are never sent anywhere.
- The recording settings let you choose the conversation languages separately when they differ from the dictation ones.
- In «Recordings» the list is now on the left, and the recording you choose opens beside it.

### Fixed
- Movo splits one person into several speakers much less often. To fix a recording you already have with its audio, open it and choose «Process again» in the «…» menu.

## 1.2.7 — 2026-12-15

### Fixed
- On some PCs Movo didn't start and Windows said that VCRUNTIME140.dll was not found. Movo no longer needs that file, and there is nothing extra to install.

## 1.2.6 — 2026-12-12

### New
- The «Text» section has a new switch, «Fit the text to the field». Movo looks at the text around the cursor: it starts with a capital letter at the start of a sentence and a small one in the middle, puts a space before the text when it would otherwise stick to the word before, and adds a period and a space after the text only where they belong. If a period or question mark already follows the cursor, no second one appears. If a program doesn't show Movo the text in the field, the text goes in as a sentence: capital letter, period and a space. The separate first-letter, end and space settings are now under «More» and apply when the switch is off. A new install has the switch on; it is also on if you had chosen «Automatic» before, otherwise turn it on yourself.

### Fixed
- If a message notification comes while you record a voice message, Movo no longer offers to record a conversation. The offer shows once the other person has been talking for a few seconds.
- When the text couldn't be pasted, the pill now says so in yellow with a clipboard icon and keeps the message up longer, with a bar at the bottom showing how long it stays. The message now fits in full. The text stays on the clipboard: paste it with Ctrl+V. Movo notes each such case in paste-failures.log next to its settings: which program was open and what read the clipboard. Your dictated text is not in it.

[changelog/](changelog/)

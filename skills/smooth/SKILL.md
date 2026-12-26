---
name: smooth
description: Use the to-do list, calendar, timer, focus mode, do not disturb and on-screen messages of Smooth, the user's Windows shell, through the smoothctl command. Use when the user asks to add, list or tick off a to-do, start or stop focus mode or a timer, turn notifications off or on, or be told on screen when something is done.
---

Run `smoothctl help` for all commands. The usual ones:

```
smoothctl todo add --plain "Review the pull request"
smoothctl todo add "Dentist tomorrow 3pm"
smoothctl todo
smoothctl todo done "pull request"
smoothctl focus 45m
smoothctl focus stop
smoothctl timer 10m
smoothctl dnd on
smoothctl say "Build done" "All tests pass"
smoothctl --json status
```

- Without `--plain`, days and times are taken out of the text, and something with a time goes to the calendar instead of the list. Use `--plain`
  for text you wrote yourself, and leave it out when the user names a day or a time they mean.
- A to-do you add from a T3 Code thread on this computer leads back to that thread by itself. Use `--link LINK` for another thread or an https page.
- Name a to-do by its text rather than its number: numbers move when something is removed.
- There is one timer, and focus is a kind of timer. Starting one replaces what runs, so look at `smoothctl status` first, and ask before
  you replace a timer the user started.
- During focus, `say` is held back and shown when focus is over. During do not disturb it is refused (exit code 1). Do not switch those off to
  get a message through.
- Remove to-dos, or change focus and do not disturb, only when the user asked for it.
- Exit code 0 is done, 1 is refused with the reason, 2 means Smooth is not running. Do not start it yourself.

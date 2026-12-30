---
title: Android changelog
description: Release notes for Aven for Android.
---

## Unreleased

## 0.4.0 — in review

- New: Tell Aven can create, rename and delete projects, link related tasks and blockers, organize epics, defer tasks and delete tasks.
- UX: Tell Aven collects all pending changes in one card below the latest message, so it's clear what Apply will do. Tap a change to leave it out. Applied changes shrink to a single line with Undo.
- UX: Share a task's image from its full-screen preview.
- Fix: The queue updates right away after you change a task from its details, including while offline.
- Fix: **New chat** in Tell Aven opens right away after you confirm leaving a chat with pending changes.
- Fix: A chat started from a task keeps that task as context if you stop the first request.
- Fix: When Tell Aven can't open a chat, it offers **Retry** and keeps your draft.
- Fix: Tell Aven no longer adds blank notes.
- Fix: Disconnecting and erasing device data also forgets AI consent and Tell Aven choices.

## 0.3.2 (2026-11-13)

- New: Share one diagnostic file from Settings to help troubleshoot sync, pairing and AI problems. Nothing is sent unless you choose to share it.
- UX: Tell Aven highlights the words changed in task descriptions.

## 0.3.1 — in review

- New: Share readable diagnostics when pairing fails to help troubleshoot the connection. Reports stay on your phone until you choose to share them.

## 0.3.0 (2026-10-31)

- **Tell Aven** turns a typed or spoken request into task drafts you review before anything changes. It can search and answer questions about your tasks, use a photo as context, and open from task detail with that task attached. Chats stay on your phone.
- Voice input in Tell Aven offers on-device and alternative transcription providers, with a choice in Settings.
- Add notes to a task from task detail.
- Create new labels from the label picker's search and while editing a task.
- Task priority is drawn as signal bars.
- Task lists follow to another workspace when the one you're viewing is deleted on another device.
- Sync retries brief failures before showing them.
- Fix: Dialogs keep their side margins.
- Fix: The sync headline stays centered as its status changes.
- Fix: The undo toast stays at full size while it is shown.

## 0.2.0 (2026-10-16)

- Capture suggests one-tap label chips while typing, prioritizing labels named in the title and frequently used in the project. Reuse the labels from the project's latest labelled task, or open the full picker with **…**.
- The label picker keeps selected labels visible as removable chips and offers frequently used labels. Capture and edit show selected labels as chips instead of a count.
- The capture title stays beside Close while the details scroll, replacing the separate **New task** heading.
- **All tasks** shows open tasks by default. **Open tasks** and **All statuses** shortcuts preserve other filters; priority and label choices have their own menu pages, and the filter button stays in place while selecting.
- Search focuses automatically the first time its tab opens, without reopening the keyboard when returning from a task.
- Settings has a **Suggest an improvement** link for bugs, ideas, and clunky workflows.
- Fix: Capture ignores whitespace-only changes when asking to discard a draft, and changing only its project now asks for confirmation.
- Sort, filter and search **All tasks** in a project: sort by date added, last updated, priority, due date or title; filter by status, priority and label; and pull down to search. The Tasks tab gets the same **All tasks** view for the whole workspace, next to Queue and Epics.
- Swipe tasks in **All tasks** like in the Queue: right to mark done, left to snooze until tomorrow, with Undo.
- Fix: Done and canceled tasks are no longer shown as overdue. With the due date sort, they appear under **Earlier** with their due date.
- Perf: **All tasks** opens smoothly with around a thousand tasks, and returning from a task no longer reloads the list.
- With an empty query, the Search tab shows the five most recently added tasks, with **Show all** to see the rest.
- Long-press a task to set its due date or snooze it with quick picks such as Tomorrow, Next week or Weekend, with Undo. The editor's Availability field is now called **Available from**.
- Create projects on Android: type a new name in the capture project picker or the Projects tab filter and choose **Create "…"**.
- Capturing a task in a workspace with no projects creates an **Inbox** project when you save, instead of asking you to sync a project first.
- Choose the default project for new tasks in Settings: the last one used (the default), none, or a specific project. Each device remembers it per workspace.
- Project colors match the terminal app, using 14 colors tuned for light and dark mode.
- Join sync hosted by Aven Cloud or your own Aven server. Pairing and Settings show which one the phone uses.
- When sync has been deleted on the server, the app says so, stops syncing automatically, and offers **Disconnect to pair again**. **Sync now** still checks.
- Joining with an invitation for a deleted sync explains that sync must be set up again on the computer, instead of reporting an expired invitation.
- Leaving a pairing that can still be retried asks before discarding it.
- Clearer sync errors: connection problems give advice that fits Aven Cloud or a self-hosted server, an app too old for its server says to update, hosting refusals (paused, storage limit, unavailable) explain what to do, and a reverse proxy that rejects large requests suggests raising its body limit to at least 8 MB.
- Fix: An invitation with an unusable server address asks for a new invitation instead of suggesting a network check.
- The capture dialog has more room while typing: the note under the Capture button is gone.

## 0.1.0 (2026-10-08)

- Initial release of Aven for Android, a companion to the [aven](https://aventasks.dev/) task manager. Capture tasks, work through the queue and epics, browse projects, search, and edit tasks with Markdown descriptions, notes, relationships and attachments.
- End-to-end encrypted sync with Aven on your computer: pair by scanning a QR code or pasting an invitation. Tasks stay available offline.
- Delete and restore tasks, with Undo.
- Open-source license notices are available offline, and Contact support opens Aven's support page.
- The app collects no data.

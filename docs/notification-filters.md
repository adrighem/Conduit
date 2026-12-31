# Notification filters

Open **Preferences → Notifications → Notify me about**. Selected triggers keeps the existing switches, names and keywords. All messages includes ordinary posts. The tags option includes direct mentions of you and Slack broadcasts to @here, @channel or @everyone. Only @me requires a direct Slack mention of you. A DM by itself is not a mention.

For an agent-generated filter, choose **Custom JSON → Edit JSON filter** and paste a JSON object like this one. Replace the example conversation and user IDs.

```json
{
  "rules": [
    {"mention": "me"},
    {"dm": true},
    {"thread": true},
    {"mention": "broadcast", "channels": ["C123", "G456"]},
    {"from": ["U123"], "contains": ["urgent", "incident"], "exclude": ["drill"]}
  ]
}
```

Ask your agent to return only JSON following these rules. No Slack token or message history is needed.

- Any matching rule permits an alert. Every field in that rule must match. Exclusions only apply within their own rule.
- `mention` accepts `me`, `broadcast` or `any` (either). `dm` takes a boolean and includes group DMs.
- `thread: true` includes incoming replies even in threads you have never joined. Use `thread: false` for top-level messages. Custom rules replace the standard switches.
- `channels` and `from` are lists of exact conversation and author IDs. Any ID in the list matches.
- `contains` matches any listed substring. `exclude` vetoes that rule on any listed substring. Both ignore case and accents. No regular expressions or executable code.
- Use 1–64 rules, at least one field besides `exclude` per rule, 1–64 nonempty strings per list, 128 bytes per string and 16 KiB total. Unknown fields are rejected.

Rules are stored locally in desktop settings. All modes respect the master switch and suppress your own posts, muted conversations, history replays and the conversation currently in focus. A thread reply is suppressed only when that thread is open in the focused conversation. Unread indicators are independent. Delivery depends on Slack providing the event. Use Socket Mode for timely notifications across conversations and threads.

Closing the window keeps Conduit connected. Reopen it from the tray or app launcher. Use **Ctrl+Q** or **Quit** to stop it. **Preferences → Notifications → Send a test notification** checks desktop delivery without contacting Slack. Each conversation keeps its latest notification until opened or dismissed, subject to desktop notification settings.

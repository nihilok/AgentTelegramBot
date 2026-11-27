# AgentTelegramBot (Rust + Teloxide)

A lightweight, generic Telegram bot and local IPC server that bridges AI coding agents (**Antigravity CLI / AGY**, **Claude Code**, **Codex**, etc.) with your mobile phone via Telegram.

---

## 🌟 Key Features

- 🔔 **Multi-Agent Notifications**: Receive formatted alerts when an agent finishes a task, hits an error, or asks for user input.
- 💬 **Swipe-to-Reply Context Routing**: Built-in SQLite database tracks `telegram_message_id <-> session_id`. Swipe **Reply** on any Telegram notification to route your response directly into that specific agent session.
- 🗃️ **Generic Agent Data Model**: Designed to support `agy`, `claude`, `codex`, or arbitrary custom scripts.
- 🔌 **Antigravity Hooks Integration**: Automatically alerts you when `ask_question` is called or when a session completes, and injects your Telegram replies directly into subsequent agent turns via `PreInvocation`.
- 🚀 **Built-in Local IPC Server**: Runs an internal `axum` HTTP server (default `http://127.0.0.1:8765`) for fast, local communication without external dependencies.
- ⚡ **Helper CLI (`agent-ping` / `agy-ping`)**: Easy one-line tool for scripts, agents, or hooks to send alerts or wait for replies.

---

## 🏗️ Architecture

```
                                      +-------------------------+
                                      |  Telegram (User Phone)  |
                                      +------------+------------+
                                                   ^
                                           polling | replies / alerts
                                                   v
+------------------------+            +------------+------------+
| AI Agent / Hook / CLI  |  HTTP POST |                         |
| (Antigravity / Claude) +----------->+    AgentTelegramBot     |
|                        |   /notify  |  (Teloxide Bot + Axum)  |
|   agy-hook-notify      +<-----------+                         |
|   agent-ping           |  GET/inbox |       [SQLite DB]       |
+------------------------+            +-------------------------+
```

### SQLite Schema (`~/.gemini/antigravity-cli/agent_bot.db`)
- `sessions`: Tracks active sessions (`session_id`, `source`, `title`, `workspace`, `last_active_at`).
- `message_mappings`: Maps Telegram message IDs to agent sessions (`telegram_message_id`, `chat_id`, `session_id`, `source`).
- `inbox_messages`: Queues inbound messages sent from Telegram for agents to consume.
- `active_user_targets`: Tracks which session is currently targeted if not replying directly.

---

## 🛠️ Configuration (`.env`)

Copy `.env.example` to `.env`:

```env
# Required: Telegram Bot Token from @BotFather
TELOXIDE_TOKEN=your_telegram_bot_token_here

# Required: Whitelist of authorised Telegram User IDs (e.g., [123456789])
AUTHORISED_USERS=[123456789]

# Optional: Default Telegram chat ID for outbound alerts
DEFAULT_CHAT_ID=123456789

# Optional: Local HTTP IPC bind address (default 127.0.0.1:8765)
BIND_ADDR=127.0.0.1:8765

# Optional: SQLite Database path (default ~/.gemini/antigravity-cli/agent_bot.db)
DB_PATH=~/.gemini/antigravity-cli/agent_bot.db
```

---

## 📡 HTTP IPC API Endpoints

| Endpoint | Method | Description |
| :--- | :--- | :--- |
| `/notify` (or `/ping`) | `POST` | Sends an alert to Telegram and records the session mapping. |
| `/inbox/{session_id}` | `GET` | Fetches pending user replies for `session_id`. Pass `?consume=true` to mark read. |
| `/inbox/{session_id}/ack` | `POST` | Acknowledges and clears pending messages for `session_id`. |
| `/sessions` | `GET` | Returns recent sessions tracked by the bot. |
| `/health` | `GET` | Health check endpoint. |

### Example Notification Payload:
```json
{
  "source": "agy",
  "session_id": "70ca591d-d48a-4875-9358-2057e1bf4149",
  "title": "Database Refactoring",
  "message": "Migration completed. Do you want to run tests now?",
  "urgency": "action_required",
  "workspace": "/path/to/project"
}
```

---

## 📟 CLI Usage (`agent-ping` / `agy-ping`)

A Python helper is installed at `~/.local/bin/agent-ping` (and symlinked as `agy-ping`):

```bash
# Basic notification (auto-detects current active agy session & title)
agy-ping "Finished building release artifact"

# Explicit urgency and title
agent-ping -t "Deploy Gate" -u action_required "Waiting for production approval"

# Wait synchronously for user to reply on Telegram
agent-ping "Should we drop the legacy table? (Reply yes/no)" --wait-reply --timeout 60
```

---

## 🪝 Antigravity Lifecycle Hooks

Configured in `~/.gemini/config/hooks.json`:
- **`PreToolUse`** on `ask_question`: When the agent asks a multiple choice or design question, an alert is sent to Telegram with the question options.
- **`PreInvocation`**: Automatically queries the bot inbox for any replies you sent on Telegram and injects them as user messages into the session.
- **`Stop`**: Alerts you when the agent reaches `model_stop` or encounters an error.

---

## ⚙️ Running as a Service

```bash
# Copy unit file to user systemd
cp agent-bot.service ~/.config/systemd/user/
systemctl --user daemon-reload

# Start and enable on boot
systemctl --user enable --now agent-bot

# Check logs
journalctl --user -u agent-bot -f
```

---

## 🌐 Multi-Host Setup (Single Bot Across Machines)

Because Telegram only allows one `getUpdates` poller per bot token, run **one** `agent-telegram-bot` instance as a hub (e.g. on your always-on workstation) and connect satellite machines over an SSH tunnel:

1. **On each satellite machine** (e.g. a laptop or secondary workstation):
   * Install `scripts/agy-hook-notify`, `scripts/agent-wakeup`, and `scripts/agent-ping` into `~/.local/bin/`.
   * Configure `~/.gemini/config/hooks.json` with the `agent-telegram-bot` hooks (if local port `8765` is already in use, forward an alternate port like `18765:127.0.0.1:8765` and pass `--port 18765` to `agy-hook-notify`).
   * Ensure `herdr`'s `antigravity_cli` `PreInvocation` hook (`herdr-agent-state.sh`) is also configured in `~/.gemini/config/hooks.json` on each machine. Because it runs on `PreInvocation`, a newly started `agy` session needs at least one prompt before `herdr` knows its `agent_session` ID for proactive `agent-wakeup` injection.
   * Forward local port `8765` to the hub via SSH:
     ```bash
     ssh -N -L 8765:127.0.0.1:8765 my-hub
     ```
     (You can keep this running with `autossh` or a `launchd`/`systemd` user service.)

2. **On the hub**:
   * Ensure passwordless SSH (`BatchMode=yes`) works from the hub to each satellite so `agent-telegram-bot` can invoke `~/.local/bin/agent-wakeup` remotely when you reply on Telegram.
   * If a satellite's reported `hostname` differs from its `~/.ssh/config` alias, add `HOST_SSH_MAP` to the hub's `.env`:
     ```env
     HOST_SSH_MAP={"my-mac.local": "my-mac"}
     ```
   * Optionally set `AGENT_BOT_HOST` in the environment to override the `hostname` shown in Telegram headers (`[AGY @ host]`).

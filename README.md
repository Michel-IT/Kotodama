<div align="center">

<img src="assets/kotodama-banner.png" alt="Kotodama" width="460">

# Kotodama · Ask every AI at once

**Free, open-source desktop app that sends one prompt to ChatGPT, Claude, Gemini, Grok, Perplexity, DeepSeek,
Mistral and more, and shows the answers side by side. Reusable prompt recipes, local history, no account with us.**

[![Latest release](https://img.shields.io/github/v/release/Michel-IT/Kotodama?style=for-the-badge&label=download&color=E7B24B)](../../releases)
[![Downloads](https://img.shields.io/github/downloads/Michel-IT/Kotodama/total?style=for-the-badge&color=C8892F)](../../releases)
[![Stars](https://img.shields.io/github/stars/Michel-IT/Kotodama?style=for-the-badge&color=E7B24B)](../../stargazers)
[![License: GPL-3.0](https://img.shields.io/badge/license-GPL--3.0-1B1407?style=for-the-badge)](LICENSE)
![Platforms](https://img.shields.io/badge/Windows%20%7C%20macOS%20%7C%20Linux-1B1407?style=for-the-badge)

`ChatGPT` · `Claude` · `Gemini` · `Grok` · `Perplexity` · `DeepSeek` · `Mistral` · `Qwen` · `Z.ai` · `Kimi` · `Poe` · `Meta AI` · `Copilot`

🔗 **[kotodama.kuramalab.net](https://kotodama.kuramalab.net)**: if you like it, leave a ⭐, it really helps.

</div>

---

<div align="center">

<img src="assets/kotodama-screenshot.png" alt="Kotodama sending one prompt to ChatGPT, Claude, Gemini and Perplexity, with the four answers side by side" width="900">

</div>

---

## 🎬 Demo (video)

<div align="center">

[![Kotodama: demo video](https://img.youtube.com/vi/HF72ZmiMUqA/maxresdefault.jpg)](https://youtu.be/HF72ZmiMUqA)

▶️ **[Watch on YouTube](https://youtu.be/HF72ZmiMUqA)**

</div>

---

## ✨ What is Kotodama

Kotodama is a **free, open-source** desktop app that brings the main AI assistants (ChatGPT, Claude, Gemini,
Grok, Perplexity, DeepSeek, Mistral, Qwen, Z.ai and more) into a **single window**. Write one prompt, pick the
providers, send: the answers arrive **side by side**, with the links and images they cite collected in their own
tabs. Reusable **recipes** (rephrase, summarise, reply, translate, search...) and a **local history** of your
conversations. You need no account with us; you sign in to each AI service as usual.

### 🤖 Use it from your AI agent (MCP)

Kotodama is also an **MCP server**. Register it from **Settings > Integrations** and Claude Code, Codex and the
Code tab of Claude Desktop can use it as a tool: read your recipes and, only if you allow it, your history; ask
ChatGPT, Gemini, Perplexity and the others to **research** a question; ask Gemini or ChatGPT for an **image**.
Every request from an agent opens a confirmation window in Kotodama: nothing is sent without your OK. The answers
go back to the agent, and so to the AI service behind it.

**Kotodama** (言霊) is a Japanese concept: the *spiritual power of words*: the idea that words can shape reality.
Hence the project's promise: **give your words power**.

## ⬇️ Download (free)

Grab the installer from the **[Releases](../../releases)** page, no account, no sign-up:

- **Windows**: `.msi` / `.exe` (NSIS)
- **macOS**: `.dmg` *(experimental)*
- **Linux**: `.deb` / `.AppImage` *(experimental)*

> ⚠️ Builds are not signed with a certificate: on first launch Windows SmartScreen / macOS Gatekeeper may show a
> warning. It's normal for an open-source project: choose "Run anyway".

## 🔒 Privacy

Kotodama itself tracks nothing and collects nothing, and has no server of its own. Your settings, recipes and
history stay on your computer, and the AI providers' logins live in your local profile. It's open source, so you
can verify it. The AI services you choose apply their own terms to what you send them.
Details: <https://kotodama.kuramalab.net/privacy.php>

## ⚖️ Provider services and responsibility

Kotodama is open source software installed directly on the user's computer. Using external providers depends on
the user's choices and permissions.

Each AI service is used with your own account and under the terms you accepted with it; Kotodama and KuramaLab are
not affiliated with any provider. Automatic sending (Kotodama typing and reading in a provider's page) stays off
until you accept the Terms and Conditions shown in the app at first launch, and only for the providers you tick:
without it the app works and the providers are used by hand. You can read the Terms again, export your consent,
change the providers or withdraw it in the app's **Settings** (About tab).

- Requests from providers: **legal@kuramalab.net**
- Reports and questions: [GitHub issues](https://github.com/Michel-IT/Kotodama/issues)

## 🛠️ Build from source

Prerequisites: **Node.js**, **Rust**, and the [Tauri prerequisites](https://tauri.app/start/prerequisites/) for
your OS.

```bash
git clone https://github.com/Michel-IT/Kotodama
cd Kotodama/desktop
npm install
npm run tauri dev      # run locally
npm run tauri build    # produce installers
```

The release installers are built by GitHub Actions (`.github/workflows/release-tauri.yml`) from **this same
source** and published on the Releases page, nothing hidden.

## 🤝 Contributing

Issues and pull requests are welcome. Open an issue to discuss bigger changes first. By contributing you agree to
license your contribution under GPL-3.0.

## 📄 License & Trademark

- **Code**: [GPL-3.0](LICENSE). You're free to use, study, modify and redistribute it; derivative works must stay
  open under the same license.
- **Trademark**: the name **"Kotodama"**, **"KuramaLab"** and the logos are **not** covered by the code license.
  Forks and derivatives must use a **different name and branding** and may not imply endorsement.

---

<div align="center">

<a href="https://kotodama.kuramalab.net"><img src="assets/kuramalab.png" alt="KuramaLab" height="68"></a>

A **KuramaLab** project · distributed free as open-source software.

</div>

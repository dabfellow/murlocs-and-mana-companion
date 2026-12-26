# Murlocs & Mana Companion

The source code, signed releases and update feed for the Murlocs & Mana Companion, a small Windows app for the
Murlocs & Mana addon in WoW: Forever. The addon works fine without it.

Get the app from the [downloads page](https://dabfellow.party/mnm/downloads).

## What it does
- Puts your binder and graded cards on the website each time you reload WoW, and brings prices and trade matches back into the addon.
- Tells you when another player has a card you want.
- Keeps the addon and itself up to date.

## Your account
The first time you click **Link & Sync**, the app makes a private key on your computer and shares your collection publicly on the website. Click **Web Portal** to sign in there. Never share the key; it stays in the app's own settings. Collections and battle records are reported by players and are not certified.

## Build it yourself
You need Node.js and Rust.

```
npm install
npm run tauri build -- --config '{"bundle":{"createUpdaterArtifacts":false}}'
```

# Remote-Control Demo

This directory contains the **static GitHub Pages demo** for
[Remote-Control](https://github.com/live-by-unix/remote-control).

**It is a demo.** All data shown is illustrative and clearly labeled.
Nothing here connects to a real Devin CLI installation.

## Deployment

Deployed automatically by the `pages` GitHub Actions workflow on pushes
to `main` that touch `demo/`. Site URL:

**https://live-by-unix.github.io/remote-control/**

## Contents

- `index.html` — single-page demo (vanilla HTML/CSS/JS, same design
  language as the real app)
- `assets/` — favicon, hero art
- `robots.txt`, `sitemap.xml` — SEO for the public page

## Rules

- Keep it visually consistent with `frontend/css/app.css`.
- Never imply a live connection; badge it "Demo — illustrative data".
- No external dependencies (no CDNs) so Pages works offline-friendly.

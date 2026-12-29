<img src="brand/icon.svg" width="72" alt="">

# brAInstorm

A Linux app where you, Claude and ChatGPT talk out loud, hands-free: they hear you, hear
each other, and stop when you speak. See [brainstorm.samluiz.com](https://brainstorm.samluiz.com).

[**Download the AppImage**](https://github.com/samluiz/brAInstorm/releases/latest/download/brAInstorm-x86_64.AppImage),
make it executable and run it. It needs x86_64, PipeWire, glibc 2.39 or newer (Fedora 40+,
Ubuntu 24.04+, Debian 13, Arch, openSUSE Tumbleweed), and Claude Desktop and ChatGPT
Desktop with your own accounts.

## Development

    packaging/test.sh               # formatting, lints and tests, in Docker, as CI runs them
    packaging/build-appimage.sh     # dist/brAInstorm-<version>-x86_64.AppImage

[docs/contract.md](docs/contract.md) explains how it works, [docs/brand.md](docs/brand.md)
the identity, [packaging/README.md](packaging/README.md) the AppImage and its licences.

## Releases

Everything lives on `main`; a tag publishes it. Set `version` in `Cargo.toml`, run
`cargo check` so that `Cargo.lock` follows, commit, then:

    git tag v0.6.1
    git push origin main v0.6.1

GitHub Actions refuses a tag that is not on `main` or differs from `Cargo.toml`, runs the
tests, builds the AppImage, runs it on Ubuntu 24.04 and Fedora 44, and publishes the
release. The website's download button always gets the newest one.

The website is `site/`, a static website on Railway. The Portuguese page is written from the
English one: after changing `site/index.html` or `scripts/site-pt.py`, run the latter. To
publish a change:

    cd site && railway up . --path-as-root --website --service landing

## Licence

[MIT](LICENSE), except two things that keep their own: the bundled Casilda library
(`crates/brainstorm-embed/vendor/`, LGPL-2.1-only) and the Bricolage Grotesque font (SIL
Open Font License).

## Independence

brAInstorm is not affiliated with or endorsed by Anthropic or OpenAI. Claude is a trademark
of Anthropic; ChatGPT is a trademark of OpenAI.

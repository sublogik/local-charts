# Contributing to Local Charts

Use the [Windows build guide](BUILDING.md) for this edition. Keep changes focused and include a short explanation of what you tested. For UI work include Windows screenshots with simulated data. Verify the layout at laptop and desktop sizes.

- Keep credentials in the platform credential store and private data in the user profile.
- Use sample fixtures for automated tests. Never commit a brokerage response, profile, token, private script, account number or contact address.
- Data sources should identify missing coverage and respect provider request limits. Keep ticker lists separate by provider.
- Add tests for behavior changes and keep help text and translations current. Preserve upstream licensing notices.
- Please review the [privacy guide](docs/privacy.md) and the [security policy](SECURITY.md) before reporting an issue.

This project is distributed under [GPL-3.0-only](LICENSE.md). Contributions are made under the same license.

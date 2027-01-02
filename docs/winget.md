# WinGet readiness

The public Windows installer is not qualified for the
[WinGet community repository](https://github.com/microsoft/winget-pkgs).
Do not submit a manifest until the proof below exists.

Install today with the [Windows line](releases.md) or the setup program on the
[releases page](https://github.com/ashlrai/spool/releases). Both Windows packages
have [no Authenticode signature](signing.md#windows).

## What a release already has

Each public release publishes two Windows setup programs and two command-line
programs:

| Computer | App | Command line |
| --- | --- | --- |
| Windows, x64 | `Spool-vX.Y.Z-x86_64-pc-windows-msvc-setup.exe` | `spool-vX.Y.Z-x86_64-pc-windows-msvc.exe` |
| Windows, Arm | `Spool-vX.Y.Z-aarch64-pc-windows-msvc-setup.exe` | `spool-vX.Y.Z-aarch64-pc-windows-msvc.exe` |

There is no MSI, MSIX or portable zip. The setup program is a Nullsoft installer.
The architecture of a WinGet manifest is the architecture of the installed app,
not the 32-bit launcher in the setup file. `SHA256SUMS` on the same release names
the hash of each file. GitHub provenance is a separate check, described in
[Download and update](releases.md#check-a-download-before-you-run-it).

The command-line files are ordinary programs, not installers. A WinGet package
for the app uses the setup programs. A later portable package for the command
line would be a second identifier.

## Candidate identity

These are proposed names, not a submitted package. Before submitting, check the
community repository, its open pull requests, and the live WinGet catalog for
existing packages and identifiers.

| Field | Candidate |
| --- | --- |
| PackageIdentifier | `Ashlr.Spool` |
| Publisher | Observe the Add/Remove Programs `Publisher` after a real install |
| PackageName | `Spool`, subject to the observed installed `DisplayName` |
| Moniker | `spool` |
| PackageVersion | The release version, such as `0.1.62` |
| InstallerType | `nullsoft` |
| Scope | `user`, because the setup file asks to run as the current user |

`AshlrAI.Spool` is another candidate. Prefer one stable publisher folder.

The desktop program's version resource is not an observed registry value.
Match the actual publisher, display name and version to the manifest, or map
any differences through `AppsAndFeaturesEntries`.

## What still has to be proved

The WinGet community repository requires multi-file manifests and unattended
installation, normally silent with progress. Choose a supported schema that
passes current validation. The checks below also qualify silent install and
uninstall, and correlation with Add/Remove Programs. Official rules:
[Authoring](https://github.com/microsoft/winget-pkgs/blob/master/doc/Authoring.md),
[Validation](https://github.com/microsoft/winget-pkgs/blob/master/doc/Validation.md),
[Policies](https://github.com/microsoft/winget-pkgs/blob/master/doc/Policies.md).

On a clean Windows x64 computer, and again on Arm:

1. Download the setup file for that release and compare it with `SHA256SUMS`.
2. Record `Get-AuthenticodeSignature`. The current files are unsigned.
3. Run the setup with `/S` as a standard user. Expect exit code 0 and no prompt.
4. Find the registry entry; the install script expects
   `HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\Spool`. Record its
   actual location, registry view, `DisplayName`, `DisplayVersion`, `Publisher`,
   `InstallLocation`, `UninstallString` and `QuietUninstallString`, including
   absent fields. There is no MSI product code.
5. Confirm `%LOCALAPPDATA%\Spool\spool-desktop.exe` starts.
6. Run the recorded quiet uninstall, or `uninstall.exe /S` if that is the file
   the installer wrote. Expect exit code 0 and removal of the uninstall entry,
   installed executables and shortcuts. Record any retained user data.
7. Only after those steps pass, validate the multi-file manifest with
   `winget validate`. Test installation through WinGet in its default unattended
   mode and with `--silent`, verify identity and version with `winget list`, and
   test uninstall through WinGet.

The [v0.1.62 install workflow](https://github.com/ashlrai/spool/actions/runs/53203898099)
passed on hosted Windows x64 and Arm runners in PowerShell 5.1 and 7. The website
line invokes setup with `/S`; it checks that the installed executable exists
and that repeating installation leaves it unchanged. This does not establish
standard-user installation on a clean machine, desktop launch, registry values,
silent uninstall or WinGet itself.

Community policy does not generally require Authenticode for EXE installers.
Unsigned files can still fail SmartScreen, Smart App Control or a validation
scan. Leave those protections on. No untested installer is qualified here.

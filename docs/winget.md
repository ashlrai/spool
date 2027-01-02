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

These names are unused in `microsoft/winget-pkgs` as of this page. They are a
proposal, not a submitted package.

| Field | Candidate |
| --- | --- |
| PackageIdentifier | `Ashlr.Spool` |
| Publisher | Must match the Add/Remove Programs `Publisher` after a real install |
| PackageName | `Spool`, if that is the installed `DisplayName` |
| Moniker | `spool` |
| PackageVersion | The release version, such as `0.1.62` |
| InstallerType | `nullsoft` |
| Scope | `user`, because the setup file asks to run as the current user |

`AshlrAI.Spool` is also unused. Prefer one publisher folder and keep it.

The desktop program's version resource names the company `ashlr`. That is not
yet an observed registry value. Do not copy it into a manifest until a Windows
install writes the same `Publisher`.

## What still has to be proved

WinGet requires a multi-file manifest, schema 1.28.0, a silent install, a silent
uninstall, and a match with Add/Remove Programs. Official rules:
[Authoring](https://github.com/microsoft/winget-pkgs/blob/master/doc/Authoring.md),
[Validation](https://github.com/microsoft/winget-pkgs/blob/master/doc/Validation.md),
[Policies](https://github.com/microsoft/winget-pkgs/blob/master/doc/Policies.md).

On a clean Windows x64 computer, and again on Arm:

1. Download the setup file for that release and compare it with `SHA256SUMS`.
2. Record `Get-AuthenticodeSignature`. The current files are unsigned.
3. Run the setup with `/S` as a standard user. Expect exit code 0 and no prompt.
4. Read `HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\Spool`. Record
   `DisplayName`, `DisplayVersion`, `Publisher`, `InstallLocation`,
   `UninstallString` and `QuietUninstallString`. There is no MSI product code.
5. Confirm `%LOCALAPPDATA%\Spool\spool-desktop.exe` starts.
6. Run the recorded quiet uninstall, or `uninstall.exe /S` if that is the file
   the installer wrote. Expect exit code 0, the uninstall key gone, and the app
   files gone.
7. Repeat with `winget validate` and `winget install --manifest` only after those
   steps pass.

The project's install workflow runs the website line, including the app, on
Windows. That is not this proof. Silent uninstall, registry values and WinGet
itself have not been recorded here.

Microsoft's community repository has accepted unsigned EXE installers. Unsigned
files can still fail SmartScreen, Smart App Control, or a validation scan. This
page does not treat an unsigned or untested setup file as qualified.

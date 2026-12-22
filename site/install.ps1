# Install the newest Spool command line, or update it:
#
#   irm https://spool.ashlr.ai/install.ps1 | iex
#
# It downloads one file, compares it with the checksum of its release and puts it
# in %LOCALAPPDATA%\Programs\Spool, or in SPOOL_INSTALL_DIR. It changes nothing
# else, and nothing at all when the newest one is already there.
# To check who built a file, see
# https://github.com/ashlrai/spool/blob/main/docs/releases.md
& {
  $ErrorActionPreference = 'Stop'
  $ProgressPreference = 'SilentlyContinue'
  $from = if ($env:SPOOL_RELEASES) { $env:SPOOL_RELEASES } else { 'https://github.com/ashlrai/spool/releases' }
  $to = if ($env:SPOOL_INSTALL_DIR) { $env:SPOOL_INSTALL_DIR } else { "$env:LOCALAPPDATA\Programs\Spool" }
  $build = 'Build it from source instead: https://github.com/ashlrai/spool#install'

  # A 32-bit shell names the real processor in the second variable.
  $cpu = if ($env:PROCESSOR_ARCHITEW6432) { $env:PROCESSOR_ARCHITEW6432 } else { $env:PROCESSOR_ARCHITECTURE }
  $system = switch ($cpu) {
    'AMD64' { 'x86_64-pc-windows-msvc' }
    'ARM64' { 'aarch64-pc-windows-msvc' }
    default { throw "There is no download for $cpu. $build" }
  }

  # Get-FileHash is missing where a newer PowerShell has started an older one.
  $sum = {
    $bytes = [IO.File]::ReadAllBytes((Get-Item $args[0]).FullName)
    [BitConverter]::ToString([Security.Cryptography.SHA256]::Create().ComputeHash($bytes)) -replace '-'
  }

  $room = Join-Path ([IO.Path]::GetTempPath()) "spool-$([Guid]::NewGuid())"
  New-Item -ItemType Directory $room | Out-Null
  try {
    Invoke-WebRequest "$from/latest/download/SHA256SUMS" -OutFile "$room\SHA256SUMS" -UseBasicParsing
    $row = Select-String "$room\SHA256SUMS" -Pattern "^([0-9a-f]{64}) [ *](spool-(v[0-9.]+)-$system\.exe)$"
    if (-not $row) { throw "The newest release has no file for $system. $build" }
    $found = $row.Matches[0].Groups
    $tag = $found[3].Value
    if ((Test-Path "$to\spool.exe") -and (& $sum "$to\spool.exe") -eq $found[1].Value) {
      Write-Output "Spool $($tag.Substring(1)) is already here: $to\spool.exe"
    } else {
      Write-Output "Downloading Spool $($tag.Substring(1))"
      Invoke-WebRequest "$from/download/$tag/$($found[2].Value)" -OutFile "$room\spool.exe" -UseBasicParsing
      if ((& $sum "$room\spool.exe") -ne $found[1].Value) {
        throw 'The download does not match its checksum. Nothing was installed.'
      }
      & "$room\spool.exe" --version | Out-Null
      if ($LASTEXITCODE) { throw "This system cannot run the download. $build" }

      New-Item -ItemType Directory -Force $to | Out-Null
      # A program that runs cannot be replaced, but it can be moved aside.
      if (Test-Path "$to\spool.exe") { Move-Item -Force "$to\spool.exe" "$to\spool.old.exe" }
      Move-Item "$room\spool.exe" "$to\spool.exe"
      Write-Output "It is here: $to\spool.exe"
    }
  } finally {
    Remove-Item -Recurse -Force $room
  }

  $first = Get-Command spool -ErrorAction SilentlyContinue
  if (-not $first) {
    Write-Output "Add it to your path, then open a new window:"
    Write-Output "  [Environment]::SetEnvironmentVariable('Path', '$to;' + [Environment]::GetEnvironmentVariable('Path', 'User'), 'User')"
  } elseif ($first.Source -ne "$to\spool.exe") {
    Write-Output "Another one comes first in your path: $($first.Source)"
  }
  Write-Output 'See it work, without an account: spool up spool-demo'
}

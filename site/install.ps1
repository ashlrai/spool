# Install the newest Spool command line, or update it:
#
#   irm https://spoolsf.com/install.ps1 | iex
#
# The same with the app:
#
#   $env:SPOOL_APP = 1; irm https://spoolsf.com/install.ps1 | iex
#
# It compares each file with the checksum of its release. The command line goes to
# %LOCALAPPDATA%\Programs\Spool, or to SPOOL_INSTALL_DIR. The app has a setup program,
# which runs without questions here. Nothing else changes, and nothing at all when the
# newest one, or a newer one, is already there.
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

  # GitHub is busy at times, and another program can look into a new file.
  $try = {
    param($step)
    foreach ($wait in 1, 2, 4, 0) {
      try { return & $step } catch { if (-not $wait) { throw } }
      Start-Sleep $wait
    }
  }

  # Whether that version is higher than the release. For some minutes after a release,
  # some of GitHub's servers still name the one before it.
  $newer = { ($args[0] -as [version]) -gt [version]$version }

  # Download a file of the release and compare it with the checksum named there.
  $fetch = {
    param($name)
    & $try { Invoke-WebRequest "$from/download/$tag/$name" -OutFile "$room\$name" -UseBasicParsing }
    $row = Select-String "$room\SHA256SUMS" -Pattern "^([0-9a-f]{64}) [ *]$name$"
    if (-not $row -or (& $sum "$room\$name") -ne $row.Matches[0].Groups[1].Value) {
      throw 'The download does not match its checksum. It was not installed.'
    }
  }

  $room = Join-Path ([IO.Path]::GetTempPath()) "spool-$([Guid]::NewGuid())"
  New-Item -ItemType Directory $room | Out-Null
  try {
    & $try { Invoke-WebRequest "$from/latest/download/SHA256SUMS" -OutFile "$room\SHA256SUMS" -UseBasicParsing }
    $row = Select-String "$room\SHA256SUMS" -Pattern "^([0-9a-f]{64}) [ *](spool-(v[0-9.]+)-$system\.exe)$"
    if (-not $row) { throw "The newest release has no file for $system. $build" }
    $found = $row.Matches[0].Groups
    $name = $found[2].Value
    $tag = $found[3].Value
    $version = $tag.Substring(1)
    $has = try { "$(& "$to\spool.exe" --version)" -replace '^spool ' } catch { }
    if ((Test-Path "$to\spool.exe") -and (& $sum "$to\spool.exe") -eq $found[1].Value) {
      Write-Output "Spool $version is already here: $to\spool.exe"
    } elseif (& $newer $has) {
      Write-Output "Spool $has is already here, newer than $version, which GitHub names now: $to\spool.exe"
    } else {
      Write-Output "Downloading Spool $version"
      & $fetch $name
      & "$room\$name" --version | Out-Null
      if ($LASTEXITCODE) { throw "This system cannot run the download. $build" }

      New-Item -ItemType Directory -Force $to | Out-Null
      # A program that runs cannot be replaced, but it can be moved aside. One that was
      # moved before and still runs keeps its name.
      Remove-Item "$to\spool.old*.exe" -ErrorAction SilentlyContinue
      $old = "$to\spool.old.exe"
      if (Test-Path $old) { $old = "$to\spool.old-$([Guid]::NewGuid()).exe" }
      $before = Test-Path "$to\spool.exe"
      if ($before) { Move-Item "$to\spool.exe" $old }
      try { Move-Item "$room\$name" "$to\spool.exe" } catch {
        if ($before) { Move-Item -Force $old "$to\spool.exe" }
        throw
      }
      Write-Output "It is here: $to\spool.exe"
    }

    if ($env:SPOOL_APP) {
      $app = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\Spool'
      $has = (Get-ItemProperty $app -ErrorAction SilentlyContinue).DisplayVersion
      if ($has -eq $version -or (& $newer $has)) {
        Write-Output "The app $has is already here: Spool, in the Start menu"
      } elseif (Get-Process spool-desktop -ErrorAction SilentlyContinue) {
        # The setup program would end it.
        throw 'The app is running. Quit Spool, then run this line again.'
      } else {
        Write-Output "Downloading the app $version"
        $name = "Spool-$tag-$system-setup.exe"
        & $fetch $name
        $setup = Start-Process "$room\$name" /S -Wait -PassThru
        if ($setup.ExitCode) { throw "The setup program stopped with code $($setup.ExitCode)." }
        Write-Output 'The app is here: Spool, in the Start menu'
      }
    }
  } finally {
    & $try { Remove-Item -Recurse -Force $room }
  }

  $first = Get-Command spool -ErrorAction SilentlyContinue
  if (-not $first) {
    Write-Output "Add it to your path, then open a new window:"
    Write-Output "  [Environment]::SetEnvironmentVariable('Path', '$to;' + [Environment]::GetEnvironmentVariable('Path', 'User'), 'User')"
  } elseif ($first.Source -ne "$to\spool.exe") {
    Write-Output "Another one comes first in your path: $($first.Source)"
  }
  $ready = $false
  $python = Get-Command python.exe -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1
  if ($python) {
    try {
      $ok = & $python.Source -I -S -B -X utf8 -c 'import sys; print(sys.version_info >= (3, 9))' 2>$null
      $ready = $LASTEXITCODE -eq 0 -and $ok -eq 'True'
    } catch { $ready = $false }
  }
  if ($ready) {
    Write-Output 'See it work, without an account: spool up spool-demo'
  } else {
    Write-Output 'Spool is installed. Put Python 3.9 or newer on PATH as python.exe before running the demo or the adapters.'
  }
}

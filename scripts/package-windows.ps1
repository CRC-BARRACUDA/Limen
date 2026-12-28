#!/usr/bin/env pwsh
# Build a release and package Windows distribution artifacts into .\dist.
#
# Produces, for the host architecture:
#   dist\Limen-<ver>-windows-<arch>.7z           distribution archive (GUI + CLI + LICENSE)
#   dist\Limen-<ver>-windows-<arch>.7z.sha256    its checksum (sha256sum format)
#   dist\Limen-<ver>-windows-<arch>.exe          raw GUI binary (for the in-app self-update)
#   dist\Limen-<ver>-windows-<arch>.7z.sig       the archive's signature, by the team's key
#   dist\Limen-<ver>-windows-<arch>.exe.sig      the raw binary's
#   dist\Limen-<ver>-windows-<arch>.7z.release.sig
#   dist\Limen-<ver>-windows-<arch>.exe.release.sig
#                                                the signatures of their release statements
#
# A release statement is the line "limen-release <ver> <file> sha256:<hex>"
# (`limen-cli release-statement`): it says which version the file is. Its
# signature is what the self-update checks; an update without it is refused.
# A file's own .sig stays for Limen 0.36.0 and for checking by hand. Upload
# them all with the build.
#
# The signatures are made with gpg (Gpg4win) and the team's key, which has to
# be in this machine's keyring; gpg asks for its passphrase. Without gpg or the
# key the build is left unsigned, and says so: Limen refuses to update to an
# unsigned build. $env:LIMEN_SIGN_KEY names another key; $env:LIMEN_SIGN = '0'
# skips signing.
#
# The in-app self-update renames a raw .exe over the running executable, so it
# needs Limen.exe published as its own release asset - the .7z is for manual
# download only (mirrors the note in package-linux.sh / README).
#
# Requires 7-Zip (7z.exe) on PATH or in a common install location.
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

# Repo root = parent of this script's dir.
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root

# Host architecture, normalized to Rust's naming (x86_64 / aarch64).
$arch = switch ($env:PROCESSOR_ARCHITECTURE) {
    'AMD64' { 'x86_64' }
    'ARM64' { 'aarch64' }
    'x86'   { 'i686' }
    default { $env:PROCESSOR_ARCHITECTURE.ToLower() }
}

# Version = first `version = "..."` line in Cargo.toml (the [workspace.package] one).
$verLine = (Select-String -Path 'Cargo.toml' -Pattern '^version' | Select-Object -First 1).Line
$ver = [regex]::Match($verLine, '"([^"]+)"').Groups[1].Value
if (-not $ver) { throw "could not read version from Cargo.toml" }
$stem = "Limen-$ver-windows-$arch"

# Resolve 7-Zip: PATH first, then common install locations, then the registry.
$sevenZipCmd = Get-Command 7z -ErrorAction SilentlyContinue
$sevenZip = if ($sevenZipCmd) { $sevenZipCmd.Source } else { $null }
if (-not $sevenZip) {
    $cands = @(
        "$env:ProgramFiles\7-Zip\7z.exe",
        "${env:ProgramFiles(x86)}\7-Zip\7z.exe",
        'C:\Programs\7-Zip\7z.exe',
        "$env:LOCALAPPDATA\Programs\7-Zip\7z.exe"
    )
    try { $rp = (Get-ItemProperty 'HKLM:\SOFTWARE\7-Zip' -ErrorAction Stop).Path; if ($rp) { $cands += (Join-Path $rp '7z.exe') } } catch {}
    $sevenZip = $cands | Where-Object { $_ -and (Test-Path $_) } | Select-Object -First 1
}
if (-not $sevenZip) { throw "7-Zip (7z.exe) not found - install it (winget install 7zip.7zip) or add it to PATH" }

# Resolve cargo: prefer PATH, fall back to the default rustup install location so
# the script runs even in a shell that hasn't picked up cargo's PATH entry yet.
$cargoCmd = Get-Command cargo -ErrorAction SilentlyContinue
$cargo = if ($cargoCmd) { $cargoCmd.Source } else { $null }
if (-not $cargo) {
    $fallback = Join-Path $env:USERPROFILE '.cargo\bin\cargo.exe'
    if (Test-Path $fallback) { $cargo = $fallback } else { throw "cargo not found on PATH or at $fallback" }
}

Write-Host ">> building release (Limen + limen-cli)"
# With the versions on record and no others: a build that would change
# Cargo.lock stops here.
& $cargo build --release --locked -p limen-gui -p limen-cli
if ($LASTEXITCODE -ne 0) { throw "cargo build failed (exit $LASTEXITCODE)" }

$dist  = Join-Path $root 'dist'
$stage = Join-Path $dist ".stage\$stem"
if (Test-Path $dist) { Remove-Item -Recurse -Force $dist }
New-Item -ItemType Directory -Force -Path $stage | Out-Null

Write-Host ">> staging artifacts"
# Windows keeps debug info in a separate .pdb, so the release .exe is already
# lean - no strip step needed (unlike Linux).
Copy-Item 'target\release\Limen.exe'     (Join-Path $stage 'Limen.exe')
Copy-Item 'target\release\limen-cli.exe' (Join-Path $stage 'limen-cli.exe')
Copy-Item 'LICENSE'                      (Join-Path $stage 'LICENSE')
# JetBrains Mono is embedded in the GUI binary; the OFL requires its licence to
# travel with any redistribution.
Copy-Item 'resources\fonts\JetBrainsMono-OFL.txt' (Join-Path $stage 'JetBrainsMono-OFL.txt')

Write-Host ">> writing $stem.7z"
$archive = Join-Path $dist "$stem.7z"
# Archive the stem dir itself so the .7z contains a top-level <stem>\ folder,
# matching the Linux tarball layout. -mx=9 = max compression.
& $sevenZip a -t7z -mx=9 -bso0 -bsp0 $archive $stage | Out-Null
if ($LASTEXITCODE -ne 0) { throw "7z failed (exit $LASTEXITCODE)" }

# Also drop the raw GUI binary next to the archive for the self-updater's release asset.
# It MUST carry the platform + arch tokens: the updater only considers assets whose
# name contains both, so a bare "Limen.exe" is invisible to it and the .7z gets
# picked up instead.
Copy-Item 'target\release\Limen.exe' (Join-Path $dist "$stem.exe")

Remove-Item -Recurse -Force (Join-Path $dist '.stage')

Write-Host ">> checksum"
$hash = (Get-FileHash -Algorithm SHA256 $archive).Hash.ToLower()
# sha256sum format: "<hash>  <filename>" (two spaces), so `sha256sum -c` can verify it.
"$hash  $stem.7z" | Out-File -FilePath "$archive.sha256" -Encoding ascii -NoNewline

# The team's key (CRC-BARRACUDA), by fingerprint.
$signKey = if ($env:LIMEN_SIGN_KEY) { $env:LIMEN_SIGN_KEY } else { '8D151FD231907502BBFA528E140ABA21244518B8' }
$gpg = Get-Command gpg -ErrorAction SilentlyContinue
$haveKey = $false
if ($gpg -and $env:LIMEN_SIGN -ne '0') {
    # Through cmd, so that what gpg says when the key is not there stays out
    # of PowerShell: Windows PowerShell 5.1 turns a native program's redirected
    # stderr into an error, and under 'Stop' that ends the script here instead
    # of leaving the build unsigned.
    & cmd /c "gpg --list-secret-keys $signKey >nul 2>&1"
    $haveKey = ($LASTEXITCODE -eq 0)
}
if ($env:LIMEN_SIGN -eq '0') {
    Write-Host ">> NOT SIGNED (LIMEN_SIGN=0)"
} elseif (-not $haveKey) {
    Write-Host ">> NOT SIGNED: gpg, or the signing key $signKey, is not on this machine."
    Write-Host "   Limen refuses to update to this build. Do not publish it as a release."
} else {
    Write-Host ">> signing with $signKey"
    $cli = 'target\release\limen-cli.exe'
    foreach ($file in @($archive, (Join-Path $dist "$stem.exe"))) {
        & gpg --batch --yes --local-user $signKey --detach-sign -o "$file.sig" $file
        if ($LASTEXITCODE -ne 0) { throw "gpg could not sign $file" }
        # Checked the way Limen will check it: by the keys built into this build.
        & $cli verify-signature $file "$file.sig"
        if ($LASTEXITCODE -ne 0) {
            if ($env:LIMEN_SIGN_KEY) {
                Write-Host "   (signed with LIMEN_SIGN_KEY, which is not one of the keys built into Limen)"
            } else {
                throw "the signature of $file does not verify against the keys built into Limen"
            }
        }
        # And the statement that this file is this version, signed the same
        # way. Written through cmd: PowerShell would re-encode the line, and
        # what is signed is its bytes exactly.
        $statement = Join-Path $dist '.release-statement'
        & cmd /c "$cli release-statement $ver `"$file`" > `"$statement`""
        if ($LASTEXITCODE -ne 0) { throw "limen-cli could not write the release statement of $file" }
        & gpg --batch --yes --local-user $signKey --detach-sign -o "$file.release.sig" $statement
        if ($LASTEXITCODE -ne 0) { throw "gpg could not sign the release statement of $file" }
        & $cli verify-signature $statement "$file.release.sig"
        $ok = ($LASTEXITCODE -eq 0)
        Remove-Item -Force $statement
        if (-not $ok -and -not $env:LIMEN_SIGN_KEY) {
            throw "the release statement's signature of $file does not verify against the keys built into Limen"
        }
    }
}

Write-Host ""
Write-Host "artifacts in dist\:"
Get-ChildItem $dist | Select-Object Name, @{n='Size';e={ '{0,8:N0}' -f $_.Length }}, LastWriteTime

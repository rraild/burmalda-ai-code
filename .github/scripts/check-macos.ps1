$ErrorActionPreference = 'Stop'
$dir = Join-Path $env:RUNNER_TEMP 'macos-release'
$base = "Burmalda-AI-Code_$($env:TAG.Substring(1))_macOS-arm64-unsigned"
$names = @("$base.dmg", "$base.app.tar.gz", "$base.app.tar.gz.sig")
$files = @(Get-ChildItem -LiteralPath $dir -Force)
if ($files.Count -ne 4 -or $files.Name -cnotcontains 'SHA256SUMS') { throw 'Unexpected macOS artifact' }
$checksums = @(Get-Content -LiteralPath (Join-Path $dir 'SHA256SUMS'))
if ($checksums.Count -ne 3) { throw 'Expected three checksums' }
foreach ($name in $names) {
  $file = $files | Where-Object Name -CEQ $name
  if (!$file -or $file.PSIsContainer -or !$file.Length) { throw "Missing or empty file: $name" }
  $hash = (Get-FileHash -Algorithm SHA256 -LiteralPath $file.FullName).Hash.ToLowerInvariant()
  if ($checksums -cnotcontains "$hash  $name") { throw "Checksum mismatch: $name" }
}
"MAC_DMG=$dir/$base.dmg" >> $env:GITHUB_ENV
"MAC_ARCHIVE=$dir/$base.app.tar.gz" >> $env:GITHUB_ENV

# Publishes an update:  .\release.ps1 1.0.1 "What changed"
# GitHub then builds it, and everyone's panel updates within about six hours.
param([Parameter(Mandatory)][ValidatePattern('^\d+\.\d+\.\d+$')][string]$Version, [Parameter(Mandatory)][string]$Notes)
$ErrorActionPreference = 'Stop'
Set-Location $PSScriptRoot
function Invoke-Step([string]$What, [scriptblock]$Do) { & $Do; if ($LASTEXITCODE -ne 0) { throw "$What failed. Nothing was published." } }

# Must be this app's own repository, never the folder around it.
$top = git rev-parse --show-toplevel
if (-not $top -or (Resolve-Path $top).Path -ne (Resolve-Path $PSScriptRoot).Path) { throw 'This folder is not its own Git repository yet. See "Publishing updates" in README.md.' }
# Commits here are public, so use GitHub's no-reply address unless this repository sets another.
if (-not (git config --local user.email)) { git config --local user.email 'big1111big@users.noreply.github.com' }
$file = Join-Path $PSScriptRoot 'Cargo.toml'
$text = [IO.File]::ReadAllText($file)
$old = [regex]::Match($text, '(?m)^version = "(.+?)"').Groups[1].Value
$first = -not (git tag -l 'v*')
if ([version]$Version -lt [version]$old -or ([version]$Version -eq [version]$old -and -not $first)) { throw "The version must be higher than $old." }

[IO.File]::WriteAllText($file, ([regex]'(?m)^version = ".+?"').Replace($text, "version = `"$Version`"", 1))
try {
    Invoke-Step 'The build' { cargo build --release }
    Invoke-Step 'A test' { cargo test --release }
} catch { [IO.File]::WriteAllText($file, $text); throw }
Invoke-Step 'Saving the change' { git add -A; git commit -q --allow-empty -m "Version $Version" -m $Notes }
Invoke-Step 'Tagging' { git tag -a "v$Version" -m $Notes }
Invoke-Step 'Uploading' { git push --atomic origin HEAD "v$Version" }
"Version $Version is on its way. GitHub is building it now; that takes a few minutes."

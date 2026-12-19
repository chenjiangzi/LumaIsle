# LumaIsle Windows model verification and optional packs.
# Checks the bundled files by default. A download requires -Install.
[CmdletBinding()]
param(
    [ValidateSet("core","erase","restore","studio","clothes")]
    [string]$Group="core",
    [switch]$Install,
    [string]$Root=(Split-Path -Parent $PSScriptRoot)
)
$ErrorActionPreference="Stop"
$ProgressPreference="SilentlyContinue"
$Root=(Get-Item -LiteralPath $Root -ErrorAction Stop).FullName
$manifest=Get-Content -Encoding UTF8 -Raw -LiteralPath (Join-Path $PSScriptRoot "models.json")|ConvertFrom-Json
function Get-CheckedPath([string]$Name){
    if($Name -notmatch '^(yunet\.onnx|(models|runtime|studio)/[\w.-]+\.(onnx|safetensors|gguf|dll|exe))$'){ throw "Invalid path $Name" }
    $full=[IO.Path]::GetFullPath((Join-Path $Root $Name))
    if(!$full.StartsWith($Root.TrimEnd('\')+'\',[StringComparison]::OrdinalIgnoreCase)){throw "Invalid destination"}
    foreach($item in @((Split-Path -Parent $full),$full)){
        if((Test-Path -LiteralPath $item) -and ((Get-Item -LiteralPath $item -Force).Attributes -band [IO.FileAttributes]::ReparsePoint)){
            throw "Refusing a linked target $item"
        }
    }
    return $full
}
function Test-Asset([string]$Path,[string]$SHA){
    if(!(Test-Path -LiteralPath $Path -PathType Leaf)){return $false}
    if((Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash -ne $SHA){
        throw "Checksum mismatch for $Path. Existing files are not overwritten."
    }
    return $true
}
function Receive-VerifiedFile([string]$Url,[string]$SHA,[string]$Out){
    if($Url -notmatch '^https://(huggingface\.co/[^/]+/[^/]+/resolve/[a-f0-9]{40}/|github\.com/leejet/stable-diffusion\.cpp/releases/download/)'){throw "Unexpected download source"}
    $tmp=$Out+'.'+[guid]::NewGuid().ToString('N')+'.part'
    try{
        Write-Host "Downloading $([IO.Path]::GetFileName($Out))"
        & curl.exe --proto '=https' --proto-redir '=https' -fsSL --retry 2 --connect-timeout 30 --output $tmp $Url
        if($LASTEXITCODE -ne 0 -or !(Test-Asset $tmp $SHA)){throw "Download failed"}
        [IO.File]::Move($tmp,$Out)
    }finally{
        if(Test-Path -LiteralPath $tmp){Remove-Item -LiteralPath $tmp -Force}
    }
}
function Install-StudioRuntime(){
    $info=$manifest.studio
    $needed=@()
    foreach($f in $info.files.PSObject.Properties){
        $path=Get-CheckedPath ('studio/'+$f.Name)
        if(!(Test-Asset $path $f.Value)){ $needed+=$f }
    }
    if(!$needed.Count){Write-Host "OK studio runtime";return}
    if(!$Install){throw "Missing studio runtime"}
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    $zip=Join-Path $Root ("studio/runtime-"+[guid]::NewGuid().ToString("N")+".zip")
    try{
        Receive-VerifiedFile $info.url $info.sha256 $zip
        $archive=[IO.Compression.ZipFile]::OpenRead($zip)
        try{
            foreach($f in $needed){
                $entry=@($archive.Entries|Where-Object {$_.Name -eq $f.Name})
                if($entry.Count -ne 1){throw "Expected one runtime file $($f.Name)"}
                $out=Get-CheckedPath ("studio/"+$f.Name)
                $part=$out+'.'+[guid]::NewGuid().ToString('N')+'.part'
                try{
                    [IO.Compression.ZipFileExtensions]::ExtractToFile($entry[0],$part,$false)
                    if(!(Test-Asset $part $f.Value)){throw "Runtime file unavailable"}
                    [IO.File]::Move($part,$out)
                }finally{if(Test-Path -LiteralPath $part){Remove-Item -LiteralPath $part -Force}}
            }
        }finally{$archive.Dispose()}
    }finally{if(Test-Path -LiteralPath $zip){Remove-Item -LiteralPath $zip -Force}}
}
if($Install -and $Group -eq "core"){throw 'Re-extract the Windows release for its bundled core models.'}
$items=if($Group -eq "core"){$manifest.core}else{$manifest.optional|Where-Object {$_.group -eq $Group}}
if(!$items){throw "Invalid group"}
foreach($m in $items){
    $dest=Get-CheckedPath $m.file
    if(!(Test-Asset $dest $m.sha256)){
        if(!$Install){throw "Missing $($m.file)"}
        [void][IO.Directory]::CreateDirectory((Split-Path -Parent $dest))
        Receive-VerifiedFile $m.url $m.sha256 $dest
    }
    Write-Host "OK $($m.file)"
}
if($Group -eq "studio"){ Install-StudioRuntime }
Write-Host "Verified $Group"

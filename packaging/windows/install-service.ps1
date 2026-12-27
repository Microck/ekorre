<#
.SYNOPSIS
Installs or removes the Ekorre service. Needs an elevated PowerShell.

.DESCRIPTION
Expects ekorred.exe, wintun.dll and dbip-country-lite.mmdb in the folder of -Program.

.PARAMETER Program
Path of ekorred.exe. The default is the one beside this script.

.PARAMETER UserSid
Who may control Ekorre. The default is the person who runs this script. An installer that elevates
through another administrator account must pass the SID of the person who started it.

.PARAMETER KeepUsers
Leaves the list of people who may control Ekorre as it is. For an update, which the service itself
starts as SYSTEM.

.PARAMETER Uninstall
Stops the service and removes its rules, routes and settings. Keeps the configuration.
#>
[CmdletBinding()]
param(
    [string] $Program,
    [ValidatePattern('^S-1-(?:0|[1-9][0-9]*)(?:-(?:0|[1-9][0-9]*)){1,15}$')]
    [string] $UserSid = [Security.Principal.WindowsIdentity]::GetCurrent().User.Value,
    [switch] $KeepUsers,
    [switch] $Uninstall
)

$ErrorActionPreference = 'Stop'
$ServiceName = 'Ekorre'

# Started from PowerShell 7, also through the installer, Windows PowerShell inherits a list of folders
# whose modules it cannot load, and Set-Acl is missing.
$env:PSModulePath = Join-Path $PSHOME 'Modules'

# Not as the default of the parameter: Windows PowerShell leaves $PSScriptRoot empty there when it
# runs the script with -File, as the installer does.
if (-not $Program) {
    $Program = Join-Path $PSScriptRoot 'ekorred.exe'
}

function Invoke-Checked {
    param([string] $File, [string[]] $Arguments)
    & $File @Arguments
    if ($LASTEXITCODE -ne 0) {
        throw "$File $($Arguments -join ' ') failed with code $LASTEXITCODE"
    }
}

function Test-AdministratorsOwn {
    param([string] $Path)
    try {
        $owner = (Get-Acl -LiteralPath $Path).GetOwner([Security.Principal.SecurityIdentifier])
        $owner.Value -in 'S-1-5-18', 'S-1-5-32-544'
    } catch {
        # Someone keeps administrators out of it.
        $false
    }
}

$identity = [Security.Principal.WindowsPrincipal] [Security.Principal.WindowsIdentity]::GetCurrent()
if (-not $identity.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
    throw 'Run this script in an elevated PowerShell.'
}
$Program = (Resolve-Path -LiteralPath $Program).Path

if (Get-Service -Name $ServiceName -ErrorAction SilentlyContinue) {
    Stop-Service -Name $ServiceName -Force
    Invoke-Checked 'sc.exe' @('delete', $ServiceName)
    # sc.exe delete marks the service asynchronously; wait for SCM to clear it before New-Service.
    $deadline = [DateTime]::UtcNow.AddSeconds(15)
    while (Get-Service -Name $ServiceName -ErrorAction SilentlyContinue) {
        if ([DateTime]::UtcNow -ge $deadline) {
            throw "Timed out waiting for Windows to remove the previous $ServiceName service."
        }
        Start-Sleep -Milliseconds 250
    }
}
if ($Uninstall) {
    # The filters survive the service on purpose, so this has to be the last step.
    Invoke-Checked $Program @('reset-network')
    return
}

if (-not (Test-Path -LiteralPath (Join-Path (Split-Path $Program) 'wintun.dll'))) {
    throw 'wintun.dll must lie beside ekorred.exe.'
}

# Only SYSTEM and administrators may read the configuration. S-1-5-18 and S-1-5-32-544 are their
# names in every language of Windows.
$state = Join-Path $env:ProgramData 'Ekorre'
New-Item -ItemType Directory -Path $state -Force | Out-Null

# Every user may create folders in ProgramData, so someone may have made this one before Ekorre did.
# Such a person owns it, may have given themselves rights to it, and may have put files into it.
$folder = Get-Item -LiteralPath $state -Force
if ($folder.Attributes -band [IO.FileAttributes]::ReparsePoint) {
    throw "$state is a link to another folder. Delete it and run this script again."
}
$isOurs = Test-AdministratorsOwn $state
if ($KeepUsers -and -not $isOurs) {
    throw "$state belongs to someone else, so its list of users cannot stay. Install Ekorre again."
}

# The folder comes first. `takeown /A` gives it to the administrators even where its rights keep them
# out, which `icacls /setowner` cannot do.
Invoke-Checked 'takeown.exe' @('/F', $state, '/A')
# Replaces the whole list of rights in one step, and from here on nobody else can add anything.
# `icacls` needs two steps: `/grant:r` leaves the rights of all other names, and the `/reset` that
# removes them lets every user add files, as in ProgramData, until `/inheritance:r`. In this list P
# stops inheritance, and SY (SYSTEM) and BA (administrators) get full access (FA), also to what is
# inside (OICI).
$rights = New-Object Security.AccessControl.DirectorySecurity
$rights.SetSecurityDescriptorSddlForm('D:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)')
Set-Acl -LiteralPath $state -AclObject $rights

# Ekorre keeps plain files here. `icacls /T` would follow a link and change what it leads to.
$files = @(Get-ChildItem -LiteralPath $state -Force)
foreach ($file in $files) {
    if ($file.PSIsContainer -or ($file.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
        throw "Ekorre did not make $($file.FullName). Delete it and run this script again."
    }
}
# A list of users from before must not let anyone in, and of a folder from someone else nothing
# counts: a planted configuration could send all traffic through their proxy. In a folder that this
# script made, someone could add a file until the rights above were in force, and still owns it.
$files | Where-Object {
    -not $isOurs -or ($_.Name -eq 'access.json' -and -not $KeepUsers) -or
    -not (Test-AdministratorsOwn $_.FullName)
} | Remove-Item -Force
if (Get-ChildItem -LiteralPath $state -Force) {
    Invoke-Checked 'takeown.exe' @('/F', "$state\*", '/A')
    Invoke-Checked 'icacls.exe' @("$state\*", '/reset')
}

# The service reads the list when it starts, so this comes first.
if (-not $KeepUsers) {
    $null = [Security.Principal.SecurityIdentifier]::new($UserSid)
    Invoke-Checked $Program @('authorize', $UserSid)
}

New-Service -Name $ServiceName -DisplayName 'Ekorre' -StartupType Automatic `
    -Description 'Sends the traffic of this device through your own proxies.' `
    -BinaryPathName "`"$Program`" service" | Out-Null
# A stopped service leaves the traffic blocked, so Windows starts it again after every failure.
Invoke-Checked 'sc.exe' @('failure', $ServiceName, 'reset=', '86400', 'actions=', 'restart/1000/restart/1000/restart/5000')
Invoke-Checked 'sc.exe' @('failureflag', $ServiceName, '1')
Start-Service -Name $ServiceName

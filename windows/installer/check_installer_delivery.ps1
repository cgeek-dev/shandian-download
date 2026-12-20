# Read the exact delivery files' Windows integrity labels. Never changes ACLs.
param([Parameter(Mandatory, Position=0)][string[]] $Path)
$ErrorActionPreference = 'Stop'

if (-not ('Shandian.InstallerDelivery' -as [type])) {
    Add-Type -TypeDefinition @"
using System;
using System.ComponentModel;
using System.Runtime.InteropServices;
using System.Security.Principal;

namespace Shandian {
    public static class InstallerDelivery {
        [StructLayout(LayoutKind.Sequential)]
        struct AclSize { public uint AceCount, BytesInUse, BytesFree; }
        [DllImport("advapi32.dll", CharSet = CharSet.Unicode)]
        static extern uint GetNamedSecurityInfoW(string path, int objectType, uint info,
            IntPtr owner, IntPtr group, IntPtr dacl, out IntPtr sacl, out IntPtr descriptor);
        [DllImport("advapi32.dll", SetLastError = true)]
        static extern bool GetAclInformation(IntPtr acl, out AclSize size, uint length, int type);
        [DllImport("advapi32.dll", SetLastError = true)]
        static extern bool GetAce(IntPtr acl, uint index, out IntPtr ace);
        [DllImport("kernel32.dll")] static extern IntPtr LocalFree(IntPtr pointer);

        public static bool HasLowLabel(string path) {
            // SE_FILE_OBJECT and LABEL_SECURITY_INFORMATION only; no audit or DACL reads.
            IntPtr acl, descriptor;
            uint error = GetNamedSecurityInfoW(path, 1, 0x10, IntPtr.Zero, IntPtr.Zero, IntPtr.Zero, out acl, out descriptor);
            if (error != 0) throw new Win32Exception((int)error);
            try {
                if (acl == IntPtr.Zero) return false;
                AclSize info;
                if (!GetAclInformation(acl, out info, 12, 2)) throw new Win32Exception(Marshal.GetLastWin32Error());
                for (uint i = 0; i < info.AceCount; i++) {
                    IntPtr ace;
                    if (!GetAce(acl, i, out ace)) throw new Win32Exception(Marshal.GetLastWin32Error());
                    // SYSTEM_MANDATORY_LABEL_ACE_TYPE; SID follows ACE_HEADER and Mask.
                    if (Marshal.ReadByte(ace) != 0x11) continue;
                    string sid = new SecurityIdentifier(IntPtr.Add(ace, 8)).Value;
                    if (sid == "S-1-16-4096" || sid == "S-1-16-0") return true;
                }
                return false;
            } finally { if (descriptor != IntPtr.Zero) LocalFree(descriptor); }
        }
    }
}
"@
}

foreach ($entry in $Path) {
    $file = Get-Item -LiteralPath $entry
    if ($file.PSIsContainer -or $file.Extension -ine '.exe') {
        throw "Expected an installer EXE: $entry"
    }
    if ([Shandian.InstallerDelivery]::HasLowLabel($file.FullName)) {
        throw "Low integrity label: $($file.FullName). This path is not suitable for installer delivery. Validate the intended release at its normal delivery location without changing directory security."
    }
    Write-Output "No Low integrity label: $($file.FullName)"
}

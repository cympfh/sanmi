<#
.SYNOPSIS
    Real-machine smoke test for sanmi: types a few scripted sequences into a
    fresh window with sanmi active and checks the text that ends up there.

.DESCRIPTION
    On-demand test: run it yourself after an install, when the keyboard is
    free (launch-install.cmd does not run it). Takes a few seconds and
    steals keyboard focus while it types. Writes smoke.json next to this
    script unless -OutFile is given. No administrator rights are needed.

    To restore the previous build after a FAIL, run rollback.cmd from the
    install folder (one UAC prompt). This script does not roll back itself.

    1. Opens a fresh test window in a new process, so it loads the sanmi.dll
       that was just installed (apps that were already open keep the old one):
         richedit  a RichEdit (msftedit, TSF on) window hosted by a child
                   PowerShell process. Default.
         notepad   Windows 11 Notepad. Only when no Notepad is running: with
                   one open, notepad.exe adds a tab to that window, in the old
                   process (old DLL), next to the user's own tabs.
       -Target auto (default) picks notepad when it is safe, else richedit.
    2. Makes sanmi the active input method of that window (only that process;
       the session-wide input method is restored if Windows changes it).
    3. Sends real key events (SendInput) and reads the text back (WM_GETTEXT,
       or for Notepad: Ctrl+S to a temp file).
    4. Closes the window without leaving anything behind and prints one JSON
       object: result = PASS | FAIL | ERROR.

    FAIL means sanmi produced wrong text (or let a chord through to the app):
    the build is broken. ERROR means the test could not run (no focus, sanmi
    not loaded, ...): says nothing about the build. After a FAIL, restore
    the previous build with rollback.cmd if you want to.

    Key bindings and the Japanese table are read from %APPDATA%\sanmi\config.toml
    (defaults if missing); a case whose binding cannot be typed is skipped.

    This process (and the test window it starts) sets SANMI_HISTORY=none and
    SANMI_USER_DICT=none so sanmi neither reads nor writes
    %APPDATA%\sanmi\history or user_dict.tsv (words registered by the test
    live only in the test window's memory). The user's config and other
    processes are not touched.

    Exit code: 0 PASS, 1 FAIL, 2 ERROR.

.PARAMETER Target
    auto | richedit | notepad

.PARAMETER OutFile
    Also write the JSON here. Default: smoke.json next to this script.

.PARAMETER KeyDelayMs
    Pause after each key event (default 15).

.EXAMPLE
    powershell -NoProfile -ExecutionPolicy Bypass -File .\smoke.ps1
#>
[CmdletBinding()]
param(
    [ValidateSet('auto', 'richedit', 'notepad')][string]$Target = 'auto',
    [string]$OutFile = '',
    [int]$KeyDelayMs = 15,
    # Internal: run as the RichEdit test window.
    [switch]$HostWindow,
    [string]$HostTitle = '',
    [string]$LeakFile = ''
)

$ErrorActionPreference = 'Stop'

$SanmiClsid   = [Guid]'89751E2F-34BB-47B6-A0A9-3CE45C8EBB1B'
$SanmiProfile = [Guid]'73D3CC0C-BFE0-48B4-83F1-60F4A13D3B6E'
$LangJa       = 0x0411

$native = @'
using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using System.Text;

namespace SanmiSmoke {
  [StructLayout(LayoutKind.Sequential)]
  public struct TF_INPUTPROCESSORPROFILE {
    public uint dwProfileType; public ushort langid; public Guid clsid; public Guid guidProfile;
    public Guid catid; public IntPtr hklSubstitute; public uint dwCaps; public IntPtr hkl; public uint dwFlags;
  }

  [ComImport, Guid("71c6e74c-0f28-11d8-a82a-00065b84435c"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
  interface ITfInputProcessorProfileMgr {
    void ActivateProfile(uint dwProfileType, ushort langid, ref Guid clsid, ref Guid guidProfile, IntPtr hkl, uint dwFlags);
    void DeactivateProfile();
    void GetProfile();
    void EnumProfiles();
    void ReleaseInputProcessor();
    void RegisterProfile();
    void UnregisterProfile();
    void GetActiveProfile(ref Guid catid, out TF_INPUTPROCESSORPROFILE profile);
  }

  public static class Tsf {
    static readonly Guid ClsidProfiles = new Guid("33C53A50-F456-4884-B049-85FD643ECFED");
    static readonly Guid CatKeyboard = new Guid("34745C63-B2F0-4784-8B67-5E12C8701A31");
    public const uint FOR_PROCESS = 0x10000000, FOR_SESSION = 0x20000000;
    static ITfInputProcessorProfileMgr Mgr() {
      return (ITfInputProcessorProfileMgr)Activator.CreateInstance(Type.GetTypeFromCLSID(ClsidProfiles));
    }
    public static TF_INPUTPROCESSORPROFILE Active() {
      var cat = CatKeyboard; TF_INPUTPROCESSORPROFILE p; Mgr().GetActiveProfile(ref cat, out p); return p;
    }
    public static void Activate(TF_INPUTPROCESSORPROFILE p, uint scope) {
      var c = p.clsid; var g = p.guidProfile; Mgr().ActivateProfile(p.dwProfileType, p.langid, ref c, ref g, p.hkl, scope);
    }
    public static void ActivateTip(ushort lang, Guid clsid, Guid profile, uint scope) {
      Mgr().ActivateProfile(1 /* TF_PROFILETYPE_INPUTPROCESSOR */, lang, ref clsid, ref profile, IntPtr.Zero, scope);
    }
  }

  public static class Win {
    [StructLayout(LayoutKind.Sequential)] struct KEYBDINPUT { public ushort wVk, wScan; public uint dwFlags, time; public IntPtr dwExtraInfo; }
    [StructLayout(LayoutKind.Sequential)] struct MOUSEINPUT { public int dx, dy; public uint mouseData, dwFlags, time; public IntPtr dwExtraInfo; }
    [StructLayout(LayoutKind.Explicit)] struct UNION { [FieldOffset(0)] public MOUSEINPUT mi; [FieldOffset(0)] public KEYBDINPUT ki; }
    [StructLayout(LayoutKind.Sequential)] struct INPUT { public uint type; public UNION u; }
    [DllImport("user32.dll", SetLastError = true)] static extern uint SendInput(uint n, INPUT[] inputs, int size);
    [DllImport("user32.dll")] static extern uint MapVirtualKey(uint code, uint type);
    [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
    [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h);
    [DllImport("user32.dll")] public static extern bool BringWindowToTop(IntPtr h);
    [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr h, int cmd);
    [DllImport("user32.dll")] public static extern bool IsWindow(IntPtr h);
    [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
    [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
    [DllImport("kernel32.dll")] public static extern uint GetCurrentThreadId();
    [DllImport("user32.dll")] public static extern bool AttachThreadInput(uint a, uint b, bool attach);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern IntPtr FindWindowEx(IntPtr parent, IntPtr after, string cls, string title);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetWindowText(IntPtr h, StringBuilder s, int n);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern IntPtr SendMessageTimeout(IntPtr h, uint msg, IntPtr w, StringBuilder l, uint flags, uint timeout, out IntPtr result);
    [DllImport("user32.dll")] static extern IntPtr SendMessageTimeout(IntPtr h, uint msg, IntPtr w, IntPtr l, uint flags, uint timeout, out IntPtr result);
    [DllImport("user32.dll")] public static extern bool PostMessage(IntPtr h, uint msg, IntPtr w, IntPtr l);
    delegate bool EnumProc(IntPtr h, IntPtr l);
    [DllImport("user32.dll")] static extern bool EnumWindows(EnumProc f, IntPtr l);

    public static string Title(IntPtr h) { var sb = new StringBuilder(1024); GetWindowText(h, sb, sb.Capacity); return sb.ToString(); }

    public static string GetText(IntPtr h) {
      IntPtr r;
      SendMessageTimeout(h, 0x000E /* WM_GETTEXTLENGTH */, IntPtr.Zero, IntPtr.Zero, 2, 2000, out r);
      int n = r.ToInt32();
      var sb = new StringBuilder(n + 16);
      SendMessageTimeout(h, 0x000D /* WM_GETTEXT */, (IntPtr)(n + 8), sb, 2, 2000, out r);
      return sb.ToString();
    }

    /// Visible top-level windows of a process.
    public static List<IntPtr> WindowsOf(uint pid) {
      var list = new List<IntPtr>();
      EnumWindows((h, l) => { uint p; GetWindowThreadProcessId(h, out p); if (p == pid && IsWindowVisible(h)) list.Add(h); return true; }, IntPtr.Zero);
      return list;
    }

    /// Best effort: foreground lock rules may refuse.
    public static bool Focus(IntPtr h) {
      if (GetForegroundWindow() == h) return true;
      IntPtr fg = GetForegroundWindow(); uint dummy;
      uint fgThread = fg == IntPtr.Zero ? 0 : GetWindowThreadProcessId(fg, out dummy);
      uint me = GetCurrentThreadId();
      bool attached = fgThread != 0 && fgThread != me && AttachThreadInput(me, fgThread, true);
      try {
        Key(0x12, false); Key(0x12, true);   // Alt tap: lets SetForegroundWindow through
        ShowWindow(h, 9 /* SW_RESTORE */); BringWindowToTop(h); SetForegroundWindow(h);
      } finally { if (attached) AttachThreadInput(me, fgThread, false); }
      return GetForegroundWindow() == h;
    }

    static bool IsExtended(ushort vk) {
      return vk == 0x25 || vk == 0x26 || vk == 0x27 || vk == 0x28 || vk == 0x2D || vk == 0x2E ||
             vk == 0x24 || vk == 0x23 || vk == 0x21 || vk == 0x22 || vk == 0xA3 || vk == 0xA5;
    }

    public static void Key(ushort vk, bool up) {
      var i = new INPUT[1];
      i[0].type = 1;
      i[0].u.ki.wVk = vk;
      i[0].u.ki.wScan = (ushort)MapVirtualKey(vk, 0);
      i[0].u.ki.dwFlags = (up ? 2u : 0u) | (IsExtended(vk) ? 1u : 0u);
      if (SendInput(1, i, Marshal.SizeOf(typeof(INPUT))) != 1)
        throw new InvalidOperationException("SendInput failed: " + Marshal.GetLastWin32Error());
    }
  }
}
'@

# ---------------------------------------------------------------------------
# Host window (child process): a RichEdit with TSF, records leaked chords.
# ---------------------------------------------------------------------------
if ($HostWindow) {
    # Do not read or write the user's learning history or user dictionary.
    $env:SANMI_HISTORY = 'none'
    $env:SANMI_USER_DICT = 'none'
    Add-Type -AssemblyName System.Windows.Forms
    Add-Type -TypeDefinition $native
    Add-Type -ReferencedAssemblies System.Windows.Forms, System.Drawing -TypeDefinition @'
using System;
using System.IO;
using System.Runtime.InteropServices;
using System.Windows.Forms;

namespace SanmiSmoke {
  public class TsfRichEdit : RichTextBox {
    [DllImport("kernel32.dll", CharSet = CharSet.Unicode)] static extern IntPtr LoadLibrary(string name);
    [DllImport("user32.dll")] static extern IntPtr SendMessage(IntPtr h, int msg, IntPtr w, IntPtr l);
    public string LeakFile;
    protected override CreateParams CreateParams {
      get {
        var cp = base.CreateParams;
        if (LoadLibrary("msftedit.dll") != IntPtr.Zero) cp.ClassName = "RICHEDIT50W";
        return cp;
      }
    }
    protected override void OnHandleCreated(EventArgs e) {
      base.OnHandleCreated(e);
      const int EM_SETEDITSTYLE = 0x0400 + 204, SES_USECTF = 0x00010000;
      SendMessage(Handle, EM_SETEDITSTYLE, (IntPtr)SES_USECTF, (IntPtr)SES_USECTF);
    }
    // A Ctrl chord that reaches the window was not eaten by the IME.
    protected override bool ProcessCmdKey(ref Message m, Keys keyData) {
      if ((keyData & Keys.Control) != 0 && LeakFile != null) {
        Keys k = keyData & Keys.KeyCode;
        if (k >= Keys.A && k <= Keys.Z) File.AppendAllText(LeakFile, "Ctrl+" + k + "\n");
      }
      if (keyData == (Keys.Control | Keys.I) || keyData == (Keys.Control | Keys.E) || keyData == (Keys.Control | Keys.J)
          || keyData == (Keys.Control | Keys.L) || keyData == (Keys.Control | Keys.R)) return true;  // no formatting
      return base.ProcessCmdKey(ref m, keyData);
    }
  }
}
'@
    $form = New-Object System.Windows.Forms.Form
    $form.Text = $HostTitle
    $form.Width = 640; $form.Height = 260
    $form.StartPosition = 'CenterScreen'
    $form.TopMost = $true
    $edit = New-Object SanmiSmoke.TsfRichEdit
    $edit.LeakFile = $LeakFile
    $edit.Dock = 'Fill'
    $edit.Multiline = $true
    $edit.Font = New-Object System.Drawing.Font('Yu Gothic UI', 14)
    $form.Controls.Add($edit)
    $form.Add_Shown({
        try {
            [SanmiSmoke.Tsf]::ActivateTip($LangJa, $SanmiClsid, $SanmiProfile, [SanmiSmoke.Tsf]::FOR_PROCESS)
        } catch {
            if ($LeakFile) { Add-Content -LiteralPath "$LeakFile.err" -Value "ActivateProfile: $_" }
        }
        $form.Activate(); $edit.Focus() | Out-Null
    })
    [System.Windows.Forms.Application]::Run($form)
    exit 0
}

# ---------------------------------------------------------------------------
# Driver
# ---------------------------------------------------------------------------
Add-Type -TypeDefinition $native
$started = Get-Date
$report = [ordered]@{
    result   = 'ERROR'
    version  = 'unknown'
    target   = $null
    started  = $started.ToString('yyyy-MM-ddTHH:mm:ssK')
    dll      = $null
    history  = 'none'
    cases    = @()
    leaked   = @()
    error    = $null
    duration_ms = 0
}

# Per-process only: the test window inherits this. Other apps keep the
# user's history file. Must be set before the IME is loaded.
$env:SANMI_HISTORY = 'none'
$env:SANMI_USER_DICT = 'none'

# --- settings (key bindings, Japanese table) -------------------------------
function Get-Binding([string]$text, [string]$name, [string]$default) {
    $m = [regex]::Match($text, "(?m)^\s*$name\s*=\s*\[\s*""([^""]+)""")
    if ($m.Success) { return $m.Groups[1].Value }
    if ([regex]::IsMatch($text, "(?m)^\s*$name\s*=\s*\[\s*\]")) { return '' }
    return $default
}
$configText = ''
$configPath = Join-Path $env:APPDATA 'sanmi\config.toml'
if (Test-Path -LiteralPath $configPath) { $configText = Get-Content -LiteralPath $configPath -Raw -Encoding UTF8 }
$keys = @{
    ja     = Get-Binding $configText 'convert_japanese' 'Ctrl+J'
    zh     = Get-Binding $configText 'convert_chinese' 'Ctrl+K'
    en     = Get-Binding $configText 'convert_english' 'Ctrl+E'
    kata   = Get-Binding $configText 'convert_katakana' 'Ctrl+I'
    hkata  = Get-Binding $configText 'convert_halfwidth_katakana' 'Ctrl+O'
    commit = Get-Binding $configText 'commit' 'Enter'
    raw    = Get-Binding $configText 'commit_english' 'Shift+Enter'
    bs     = Get-Binding $configText 'backspace' 'Backspace'
    cancel = Get-Binding $configText 'cancel' 'Escape'
    reg    = Get-Binding $configText 'register' 'Ctrl+R'
    smart  = Get-Binding $configText 'smart_convert' 'Space'
    next   = $null
}
# Ctrl+N (next candidate) only if it is bound: the default, or listed.
$nextLine = [regex]::Match($configText, '(?m)^\s*next_candidate\s*=\s*\[([^\]]*)\]')
$oldNext = $nextLine.Success -and $nextLine.Groups[1].Value -match '^\s*"Down"\s*,\s*"Tab"\s*$'
if (-not $nextLine.Success -or $oldNext -or $nextLine.Groups[1].Value -match '"Ctrl\+N"') { $keys.next = 'Ctrl+N' }
$tableMatch = [regex]::Match($configText, '(?m)^\s*table\s*=\s*"([^"]+)"')
$romaji = $tableMatch.Success -and $tableMatch.Groups[1].Value -match 'romaji'
$kanaDisplay = [regex]::IsMatch($configText, '(?m)^\s*display_default\s*=\s*"kana"')
# The same word in either table: konnichiwa (no dictionary needed for katakana).
$jaWord = if ($romaji) { 'konnnichiwa' } else { 'hgnlsksma' }

$vkNames = @{ Enter = 0x0D; Escape = 0x1B; Backspace = 0x08; Space = 0x20; Tab = 0x09;
              Left = 0x25; Up = 0x26; Right = 0x27; Down = 0x28 }
# "Ctrl+Shift+X" -> @{ mods = @(vk...); vk = vk } or $null if not typeable here.
function Parse-Key([string]$spec) {
    if (-not $spec) { return $null }
    $parts = $spec -split '\+'
    $mods = @()
    if ($parts.Count -gt 1) {
        foreach ($p in $parts[0..($parts.Count - 2)]) {
            switch ($p) { 'Ctrl' { $mods += 0xA2 } 'Shift' { $mods += 0xA0 } default { return $null } }
        }
    }
    $k = $parts[-1]
    if ($vkNames.ContainsKey($k)) { $vk = $vkNames[$k] }
    elseif ($k.Length -eq 1 -and $k -match '[A-Za-z0-9]') { $vk = [int][char]$k.ToUpperInvariant() }
    else { return $null }
    if ($parts.Count -eq 1 -and $k.Length -eq 1) { return $null }   # a bare letter would just type
    return @{ mods = $mods; vk = $vk }
}

$script:hwnd = [IntPtr]::Zero
function Assert-Focus {
    if ([SanmiSmoke.Win]::GetForegroundWindow() -ne $script:hwnd) {
        throw [System.InvalidOperationException]::new('focus left the test window; stopped typing')
    }
}
function Send-Vk([int]$vk, [int[]]$mods = @()) {
    Assert-Focus
    foreach ($m in $mods) { [SanmiSmoke.Win]::Key($m, $false); Start-Sleep -Milliseconds $KeyDelayMs }
    try {
        [SanmiSmoke.Win]::Key($vk, $false); Start-Sleep -Milliseconds $KeyDelayMs
        [SanmiSmoke.Win]::Key($vk, $true);  Start-Sleep -Milliseconds $KeyDelayMs
    } finally {
        foreach ($m in $mods) { [SanmiSmoke.Win]::Key($m, $true) }
    }
    Start-Sleep -Milliseconds $KeyDelayMs
}
function Send-Spec($parsed) { Send-Vk $parsed.vk $parsed.mods }
function Send-Text([string]$s) {
    foreach ($c in $s.ToCharArray()) {
        if ($c -eq ' ') { Send-Vk 0x20 }
        elseif ($c -match '[a-z0-9]') { Send-Vk ([int][char]([string]$c).ToUpperInvariant()) }
        else { throw "cannot type '$c'" }
    }
}

# --- cases -------------------------------------------------------------------
# steps: 'text:<letters>' | 'key:<name in $keys>' | 'vk:<Enter|...>' | 'check:<regex>' (mid-composition line)
$hk = [char]0xFF7A + [char]0xFF9D + [char]0xFF86 + [char]0xFF81 + [char]0xFF9C   # half-width ko n ni chi wa
$fk = [char]0x30B3 + [char]0x30F3 + [char]0x30CB + [char]0x30C1 + [char]0x30EF   # full-width ko n ni chi wa
$regMark = '\[' + [char]0x767B + [char]0x9332 + '\]'   # the registration mark (toroku)
# A SudachiDict word Mozc lacks (kimetsu no yaiba), from sanmi-ja-extra.dict.
$kimetsu = [string][char]0x9B3C + [char]0x6EC5 + [char]0x306E + [char]0x5203
$extraWord = if ($romaji) { 'kimetunoyaiba' } else { 'hsklfkdlgqsoa' }
$extraDict = @((Join-Path $env:ProgramFiles 'sanmi\sanmi-ja-extra.dict'), (Join-Path $env:APPDATA 'sanmi\sanmi-ja-extra.dict')) |
    Where-Object { Test-Path -LiteralPath $_ }
$noExtra = if ($extraDict) { $null } else { 'sanmi-ja-extra.dict is not installed' }
$midRaw = if ($kanaDisplay) { '^[^\x00-\x7F(]+$' } else { '^' + [regex]::Escape($jaWord) + '$' }
$cases = @(
    @{ name = 'raw english, spaces, Enter'; steps = @('text:hello world nihao', 'key:commit'); expect = '^hello world nihao$' },
    @{ name = 'composition shows only the typed keys'; steps = @("text:$jaWord", "check:$midRaw", 'key:commit');
       expect = if ($kanaDisplay) { '^[^\x00-\x7F(]+$' } else { '^' + [regex]::Escape($jaWord) + '$' } },
    @{ name = 'Japanese: convert + Enter'; steps = @("text:$jaWord", 'key:ja', 'key:commit');
       expect = '^[\p{IsHiragana}\p{IsKatakana}\p{IsCJKUnifiedIdeographs}\u30FC\u3005]+$' },
    @{ name = 'Japanese: a word from the supplementary dictionary'; steps = @("text:$extraWord", 'key:ja', 'key:commit');
       expect = '^' + $kimetsu + '$'; skip = $noExtra },
    @{ name = 'Chinese: convert + Enter'; steps = @('text:nihao', 'key:zh', 'key:commit'); expect = '^\p{IsCJKUnifiedIdeographs}{2}$' },
    @{ name = 'Space after convert commits with a space'; steps = @('text:nihao', 'key:zh', 'key:smart'); expect = '^\p{IsCJKUnifiedIdeographs}{2} $' },
    @{ name = 'Space: zhongguo converts as Chinese'; steps = @('text:zhongguo', 'key:smart', 'key:commit'); expect = '^\p{IsCJKUnifiedIdeographs}{2}$' },
    @{ name = 'Space: a Japanese word converts as Japanese'; steps = @("text:$jaWord", 'key:smart', 'key:commit');
       expect = '^[\p{IsHiragana}\p{IsKatakana}\p{IsCJKUnifiedIdeographs}\u30FC\u3005]+$' },
    @{ name = 'half-width katakana (chord eaten)'; steps = @("text:$jaWord", 'key:hkata', 'key:commit'); expect = '^' + $hk + '$' },
    @{ name = 'katakana, then English back to keys'; steps = @("text:$jaWord", 'key:kata', "check:^$fk$", 'key:en', 'key:commit');
       expect = '^' + [regex]::Escape($jaWord) + '$' },
    @{ name = 'English: the typed spelling is the default'; steps = @('text:teh', 'key:en', 'key:commit'); expect = '^teh$' },
    @{ name = 'English: the correction is a candidate'; steps = @('text:teh', 'key:en', 'key:en', 'key:commit'); expect = '^the$' },
    @{ name = 'Shift+Enter commits the keys'; steps = @('text:nihao', 'key:raw'); expect = '^nihao$' },
    @{ name = 'Backspace and cancel'; steps = @('text:abcd', 'key:bs', 'key:bs', 'text:x', 'key:commit', 'vk:Enter', 'text:zzz', 'key:cancel', 'text:ok', 'key:commit');
       expect = '^abx$'; extra = '^ok$' },
    # Registration (in memory only: SANMI_USER_DICT=none). The line shows
    # the registration mark while typing the word; only the word is committed.
    @{ name = 'Ctrl+R registers and commits only the word'; steps = @("text:$jaWord", 'key:reg', "check:^$regMark", 'text:abc', "check:^$regMark.*abc$", 'key:commit', "check:^$regMark.*abc$", 'key:commit');
       expect = '^abc$' },
    @{ name = 'the registered word is the first candidate'; steps = @("text:$jaWord", 'key:ja', 'key:commit'); expect = '^abc$' },
    @{ name = 'Ctrl+R then Escape keeps the composition'; steps = @('text:qwer', 'key:reg', 'text:x', 'key:cancel', 'key:commit');
       expect = '^qwer$' },
    @{ name = 'Ctrl+N picks the next candidate'; steps = @('text:teh', 'key:en', 'key:next', 'key:commit'); expect = '^the$' },
    @{ name = 'digits stay as digits on Ctrl+J'; steps = @('text:123', 'key:ja', 'key:commit'); expect = '^123$' },
    @{ name = 'Ctrl+J next candidate is positional kanji'; steps = @('text:123', 'key:ja', 'key:next', 'key:commit');
       expect = '^' + [char]0x767E + [char]0x4E8C + [char]0x5341 + [char]0x4E09 + '$' }
)

# --- helpers per target ----------------------------------------------------------
$tag = 'sanmi-smoke-' + [Guid]::NewGuid().ToString('N').Substring(0, 8)
$tmp = [IO.Path]::GetTempPath()
$leakFile = Join-Path $tmp "$tag.leaks"
$noteFile = Join-Path $tmp "$tag.txt"
$hostProc = $null
$editHwnd = [IntPtr]::Zero
$sessionBefore = $null
$restoreSession = $false

function Read-Lines {
    if ($report.target -eq 'richedit') {
        $t = [SanmiSmoke.Win]::GetText($editHwnd)
    } else {
        Send-Vk 0x53 @(0xA2)       # Ctrl+S (the file exists: saves without a dialog)
        Start-Sleep -Milliseconds 400
        $t = Get-Content -LiteralPath $noteFile -Raw -Encoding UTF8
        if ($null -eq $t) { $t = '' }
    }
    return , @($t -split "`r`n|`r|`n")
}

try {
    try { $sessionBefore = [SanmiSmoke.Tsf]::Active() } catch { }

    $installed = Join-Path $env:ProgramFiles 'sanmi\sanmi.dll'
    if (-not (Test-Path -LiteralPath $installed)) { throw "sanmi is not installed ($installed)" }
    $di = Get-Item -LiteralPath $installed
    $ver = $null
    try {
        $ver = [System.Diagnostics.FileVersionInfo]::GetVersionInfo($installed).FileVersion
        if ($ver) { $ver = $ver.Trim() }
    } catch {}
    if (-not $ver -or $ver -match '^0(\.0)+$') { $ver = 'unknown' }
    $report.version = $ver
    $report.dll = [ordered]@{ path = $installed; version = $ver; size = $di.Length; modified = $di.LastWriteTime.ToString('yyyy-MM-ddTHH:mm:ssK') }

    $target = $Target
    if ($target -eq 'auto') {
        $target = if (Get-Process -Name notepad -ErrorAction SilentlyContinue) { 'richedit' } else { 'notepad' }
    }
    if ($target -eq 'notepad' -and (Get-Process -Name notepad -ErrorAction SilentlyContinue)) {
        throw 'Notepad is already running: notepad.exe would open a tab in that window (old DLL, user tabs). Use -Target richedit.'
    }
    $report.target = $target

    if ($target -eq 'richedit') {
        $self = $PSCommandPath
        $exe = (Get-Process -Id $PID).Path
        $hostProc = Start-Process -FilePath $exe -PassThru -ArgumentList @(
            '-NoProfile', '-STA', '-ExecutionPolicy', 'Bypass', '-File', "`"$self`"",
            '-HostWindow', '-HostTitle', $tag, '-LeakFile', "`"$leakFile`"")
        $deadline = (Get-Date).AddSeconds(15)
        while ((Get-Date) -lt $deadline -and $script:hwnd -eq [IntPtr]::Zero) {
            Start-Sleep -Milliseconds 100
            $script:hwnd = [SanmiSmoke.Win]::FindWindowEx([IntPtr]::Zero, [IntPtr]::Zero, [NullString]::Value, $tag)
        }
        if ($script:hwnd -eq [IntPtr]::Zero) { throw 'test window did not appear' }
        # The only child: WinForms names the class WindowsForms10.RICHEDIT50W.app...
        $editHwnd = [SanmiSmoke.Win]::FindWindowEx($script:hwnd, [IntPtr]::Zero, [NullString]::Value, [NullString]::Value)
        if ($editHwnd -eq [IntPtr]::Zero) { throw 'the test window has no edit control' }
    } else {
        Set-Content -LiteralPath $noteFile -Value '' -NoNewline -Encoding UTF8
        Start-Process notepad.exe -ArgumentList "`"$noteFile`"" | Out-Null
        $deadline = (Get-Date).AddSeconds(15)
        while ((Get-Date) -lt $deadline -and $script:hwnd -eq [IntPtr]::Zero) {
            Start-Sleep -Milliseconds 150
            foreach ($p in Get-Process -Name notepad -ErrorAction SilentlyContinue) {
                foreach ($h in [SanmiSmoke.Win]::WindowsOf([uint32]$p.Id)) {
                    if ([SanmiSmoke.Win]::Title($h) -like "*$tag*") { $script:hwnd = $h; $hostProc = $p }
                }
            }
        }
        if ($script:hwnd -eq [IntPtr]::Zero) { throw 'Notepad window did not appear' }
        Start-Sleep -Milliseconds 500
    }

    if (-not [SanmiSmoke.Win]::Focus($script:hwnd)) {
        Start-Sleep -Milliseconds 300
        if (-not [SanmiSmoke.Win]::Focus($script:hwnd)) { throw 'could not bring the test window to the foreground' }
    }
    if ($target -eq 'notepad') {
        # Notepad: make sanmi the session's input method for the test (restored below).
        [SanmiSmoke.Tsf]::ActivateTip($LangJa, $SanmiClsid, $SanmiProfile, [SanmiSmoke.Tsf]::FOR_SESSION)
        $restoreSession = $true
    }
    Start-Sleep -Milliseconds 400

    # Precondition: the fresh process has the installed sanmi.dll loaded.
    $mods = @()
    try { $mods = @(Get-Process -Id $hostProc.Id -Module -ErrorAction Stop | Where-Object { $_.ModuleName -eq 'sanmi.dll' }) } catch { }
    if (-not $mods) {
        # TSF may load the text service on first key; type something harmless.
        Send-Vk 0x41; Send-Vk 0x1B; Start-Sleep -Milliseconds 300
        if ($report.target -eq 'richedit') { $null = Read-Lines }
        try { $mods = @(Get-Process -Id $hostProc.Id -Module -ErrorAction Stop | Where-Object { $_.ModuleName -eq 'sanmi.dll' }) } catch { }
    }
    if (-not $mods) {
        $err = if (Test-Path -LiteralPath "$leakFile.err") { Get-Content -LiteralPath "$leakFile.err" -Raw } else { '' }
        throw "sanmi.dll is not loaded in the test window (is sanmi the active input method?) $err"
    }
    if ($mods[0].FileName -ne $installed) { throw "unexpected sanmi.dll loaded: $($mods[0].FileName)" }
    # Start from an empty document (the probe above may have left an 'a' if no IME ate it).
    if ($report.target -eq 'richedit') {
        Send-Vk 0x41 @(0xA2); Send-Vk 0x2E
    }

    $parsed = @{}
    foreach ($k in $keys.Keys) { $parsed[$k] = Parse-Key $keys[$k] }
    $expectedLines = @()
    foreach ($c in $cases) {
        $result = [ordered]@{ name = $c.name; ok = $null; expect = $c.expect; actual = $null; note = $null }
        if ($c.skip) {
            $result.note = "skipped: $($c.skip)"
            $report.cases += $result
            continue
        }
        $missing = @($c.steps | Where-Object { $_ -like 'key:*' } | ForEach-Object { $_.Substring(4) } | Where-Object { -not $parsed[$_] })
        if ($missing) {
            $result.note = "skipped: binding not typeable here: $($missing -join ', ')"
            $report.cases += $result
            continue
        }
        $before = (Read-Lines).Count
        foreach ($s in $c.steps) {
            $kind, $arg = $s -split ':', 2
            switch ($kind) {
                'text' { Send-Text $arg }
                'key' { Send-Spec $parsed[$arg]; Start-Sleep -Milliseconds 120 }
                'vk' { Send-Vk $vkNames[$arg] }
                'check' {
                    # Notepad is read by saving (Ctrl+S), which would end the composition.
                    if ($report.target -ne 'richedit') { continue }
                    Start-Sleep -Milliseconds 250
                    $line = (Read-Lines)[-1]
                    if ($line -notmatch $arg) {
                        $result.ok = $false
                        $result.note = "while composing: expected /$arg/, got '$line'"
                    }
                }
            }
        }
        Start-Sleep -Milliseconds 250
        $lines = Read-Lines
        $mine = @($lines[($before - 1)..($lines.Count - 1)])
        $result.actual = $mine -join ' | '
        $okMain = $mine.Count -ge 1 -and $mine[0] -match $c.expect
        $okExtra = (-not $c.extra) -or ($mine.Count -ge 2 -and $mine[1] -match $c.extra)
        $okCount = $mine.Count -eq $(if ($c.extra) { 2 } else { 1 })
        if ($result.ok -ne $false) { $result.ok = $okMain -and $okExtra -and $okCount }
        if (-not $okCount -and -not $result.note) { $result.note = "expected $(if ($c.extra) { 2 } else { 1 }) line(s), got $($mine.Count)" }
        $report.cases += $result
        Send-Vk 0x0D    # new line for the next case (not composing: goes to the app)
    }
    Start-Sleep -Milliseconds 200

    if (Test-Path -LiteralPath $leakFile) {
        # Only chords sanmi should have eaten count (Ctrl+A etc. are the test's own).
        $chords = @($keys.Values | Where-Object { $_ -match '^Ctrl\+[A-Za-z]$' } | ForEach-Object { 'Ctrl+' + $_.Substring(5).ToUpperInvariant() })
        $report.leaked = @(Get-Content -LiteralPath $leakFile | ForEach-Object { [string]$_ } | Where-Object { $_ -and $chords -contains $_ })
    }
    if ($report.target -eq 'notepad') {
        # A leaked Ctrl+O/... opens a dialog or another window in Notepad.
        $extra = @([SanmiSmoke.Win]::WindowsOf([uint32]$hostProc.Id) | Where-Object { $_ -ne $script:hwnd })
        if ($extra) { $report.leaked += @($extra | ForEach-Object { 'window: ' + [string][SanmiSmoke.Win]::Title($_) }) }
    }
    $failed = @($report.cases | Where-Object { $_.ok -eq $false })
    $report.result = if ($failed -or $report.leaked) { 'FAIL' } else { 'PASS' }
} catch {
    $report.result = 'ERROR'
    $report.error = "$_"
} finally {
    # Never leave a modifier down.
    foreach ($m in 0xA0, 0xA2) { try { [SanmiSmoke.Win]::Key($m, $true) } catch { } }
    if ($report.target -eq 'notepad' -and $script:hwnd -ne [IntPtr]::Zero -and [SanmiSmoke.Win]::IsWindow($script:hwnd)) {
        # Close dialogs a leaked chord may have opened, save, close the tab.
        try {
            foreach ($h in [SanmiSmoke.Win]::WindowsOf([uint32]$hostProc.Id)) {
                if ($h -ne $script:hwnd) { [void][SanmiSmoke.Win]::PostMessage($h, 0x0010, [IntPtr]::Zero, [IntPtr]::Zero) }
            }
            Start-Sleep -Milliseconds 200
            if ([SanmiSmoke.Win]::GetForegroundWindow() -eq $script:hwnd) {
                [SanmiSmoke.Win]::Key(0xA2, $false); [SanmiSmoke.Win]::Key(0x53, $false); [SanmiSmoke.Win]::Key(0x53, $true)
                [SanmiSmoke.Win]::Key(0x57, $false); [SanmiSmoke.Win]::Key(0x57, $true); [SanmiSmoke.Win]::Key(0xA2, $true)
            }
            Start-Sleep -Milliseconds 600
        } catch { }
        if ($hostProc -and -not $hostProc.HasExited -and [SanmiSmoke.Win]::IsWindow($script:hwnd)) {
            # Only our window is in this process (Notepad was not running before).
            try { Stop-Process -Id $hostProc.Id -Force } catch { }
        }
    }
    if ($report.target -eq 'richedit' -and $hostProc) {
        try { if (-not $hostProc.HasExited) { Stop-Process -Id $hostProc.Id -Force } } catch { }
    }
    if ($restoreSession -and $sessionBefore) {
        try { [SanmiSmoke.Tsf]::Activate($sessionBefore, [SanmiSmoke.Tsf]::FOR_SESSION) } catch { }
    } elseif ($sessionBefore) {
        # The per-process activation should not change the session; undo if it did.
        try {
            $now = [SanmiSmoke.Tsf]::Active()
            if ($now.clsid -ne $sessionBefore.clsid -or $now.guidProfile -ne $sessionBefore.guidProfile) {
                [SanmiSmoke.Tsf]::Activate($sessionBefore, [SanmiSmoke.Tsf]::FOR_SESSION)
            }
        } catch { }
    }
    foreach ($f in $leakFile, "$leakFile.err", $noteFile) { Remove-Item -LiteralPath $f -Force -ErrorAction SilentlyContinue }
    $report.duration_ms = [int]((Get-Date) - $started).TotalMilliseconds
}

$json = $report | ConvertTo-Json -Depth 5
if (-not $HostWindow) {
    if (-not $OutFile) { $OutFile = Join-Path $PSScriptRoot 'smoke.json' }
    Set-Content -LiteralPath $OutFile -Value $json -Encoding UTF8
}
$json
switch ($report.result) { 'PASS' { exit 0 } 'FAIL' { exit 1 } default { exit 2 } }

using System;
using System.Diagnostics;
using System.IO;
using System.IO.Pipes;
using System.Runtime.InteropServices;
using System.Windows;
using System.Windows.Interop;
using System.Windows.Threading;
using Microsoft.VisualStudio.PlatformUI;
using SumatRustPDF.Vsix.Ipc;

namespace SumatRustPDF.Vsix.ToolWindows
{
    // Hosts SumatRustPDF.exe inside the Visual Studio tool window.
    // Passes VSColorTheme colors at launch and pushes live theme updates over Named Pipe IPC
    // whenever Visual Studio's theme changes.
    internal sealed class EmbeddedAppHost : HwndHost
    {
        private IntPtr _container;
        private IntPtr _child;
        private Process _proc;
        private DispatcherTimer _findTimer;
        private HwndSubclass _subclass;
        private NamedPipeServerStream _pipeServer;
        private IpcConnection _ipc;
        private string _pipeName;
        private IntPtr _bgBrush;
        private bool _themeSubscribed;

        public event Action ChildExited;
        public event Action<IpcConnection> Connected;
        public event Action PayloadMissing;

        private static string PayloadExe()
        {
            var dir = Path.GetDirectoryName(typeof(EmbeddedAppHost).Assembly.Location);
            return Path.Combine(dir ?? ".", "App", "SumatRustPDF.exe");
        }

        private static (string bg, string fg, string accent, System.Drawing.Color bgColor) ReadVsTheme()
        {
            try
            {
                string Hex(System.Drawing.Color c) => string.Format("#{0:X2}{1:X2}{2:X2}", c.R, c.G, c.B);
                var bg = VSColorTheme.GetThemedColor(EnvironmentColors.ToolWindowBackgroundColorKey);
                var fg = VSColorTheme.GetThemedColor(EnvironmentColors.ToolWindowTextColorKey);
                var accent = VSColorTheme.GetThemedColor(EnvironmentColors.SystemHighlightColorKey);
                return (Hex(bg), Hex(fg), Hex(accent), bg);
            }
            catch
            {
                var fallbackBg = System.Drawing.Color.FromArgb(0x25, 0x25, 0x26);
                return ("#252526", "#F1F1F1", "#007ACC", fallbackBg);
            }
        }

        protected override HandleRef BuildWindowCore(HandleRef hwndParent)
        {
            _container = NativeMethods.CreateWindowEx(
                0, "static", null,
                NativeMethods.WS_CHILD | NativeMethods.WS_VISIBLE | NativeMethods.WS_CLIPCHILDREN,
                0, 0, 100, 100, hwndParent.Handle, IntPtr.Zero, IntPtr.Zero, IntPtr.Zero);

            UpdateBackdropBrush();
            _subclass = new HwndSubclass(_container, OnContainerMessage);

            VSColorTheme.ThemeChanged += OnVsThemeChanged;
            _themeSubscribed = true;

            Launch();
            return new HandleRef(this, _container);
        }

        private void UpdateBackdropBrush()
        {
            var (_, _, _, bg) = ReadVsTheme();
            var next = NativeMethods.CreateSolidBrush(bg.R | (bg.G << 8) | (bg.B << 16));
            if (_bgBrush != IntPtr.Zero) NativeMethods.DeleteObject(_bgBrush);
            _bgBrush = next;
            if (_container != IntPtr.Zero) NativeMethods.InvalidateRect(_container, IntPtr.Zero, true);
        }

        private void OnVsThemeChanged(ThemeChangedEventArgs e)
        {
            try
            {
                if (Dispatcher.HasShutdownStarted || Dispatcher.HasShutdownFinished) return;
                Dispatcher.BeginInvoke(new Action(() =>
                {
                    UpdateBackdropBrush();
                    var (bg, fg, accent, _) = ReadVsTheme();
                    _ipc?.Send("setTheme", new { bg, fg, accent });
                }));
            }
            catch { /* dispatcher shutting down */ }
        }

        private void Launch()
        {
            _findTimer?.Stop();
            _findTimer = null;
            _proc?.Dispose();
            _proc = null;
            _ipc?.Dispose();
            _ipc = null;
            try { _pipeServer?.Dispose(); } catch { }
            _pipeServer = null;

            var exe = PayloadExe();
            if (!File.Exists(exe))
            {
                PayloadMissing?.Invoke();
                return;
            }

            _pipeName = "SumatRustPDFVsix." + Guid.NewGuid().ToString("N");
            try
            {
                _pipeServer = new NamedPipeServerStream(
                    _pipeName,
                    PipeDirection.InOut,
                    1,
                    PipeTransmissionMode.Byte,
                    PipeOptions.Asynchronous);

#pragma warning disable VSTHRD001, VSTHRD105, VSTHRD110
                _ = _pipeServer.WaitForConnectionAsync().ContinueWith(t =>
                {
                    if (t.IsFaulted) return;
                    try
                    {
                        _ipc = new IpcConnection(_pipeServer);
                        if (!Dispatcher.HasShutdownStarted && !Dispatcher.HasShutdownFinished)
                        {
                            Dispatcher.BeginInvoke(new Action(() =>
                            {
                                Connected?.Invoke(_ipc);
                                var (bg, fg, accent, _) = ReadVsTheme();
                                _ipc?.Send("setTheme", new { bg, fg, accent });
                            }));
                        }
                    }
                    catch { /* dispatcher shutting down / pipe gone */ }
                });
#pragma warning restore VSTHRD001, VSTHRD105, VSTHRD110
            }
            catch
            {
                _pipeName = null;
            }

            var (initBg, initFg, initAccent, _) = ReadVsTheme();
            var args = "--embed " + _container.ToInt64().ToString()
                + " --bg " + initBg
                + " --fg " + initFg
                + " --accent " + initAccent
                + (_pipeName != null ? " --ipc " + _pipeName : "");

            _proc = new Process
            {
                StartInfo = new ProcessStartInfo
                {
                    FileName = exe,
                    Arguments = args,
                    UseShellExecute = false,
                    CreateNoWindow = true,
                    WorkingDirectory = Path.GetDirectoryName(exe),
                },
                EnableRaisingEvents = true,
            };

#pragma warning disable VSTHRD001, VSTHRD110
            _proc.Exited += (_, __) =>
            {
                try
                {
                    if (Dispatcher.HasShutdownStarted || Dispatcher.HasShutdownFinished) return;
                    Dispatcher.BeginInvoke(new Action(() => ChildExited?.Invoke()));
                }
                catch { /* dispatcher gone / shutting down */ }
            };
#pragma warning restore VSTHRD001, VSTHRD110
            _proc.Start();

            _findTimer = new DispatcherTimer { Interval = TimeSpan.FromMilliseconds(50) };
            var start = Environment.TickCount;
            _findTimer.Tick += (_, __) =>
            {
                var child = NativeMethods.GetWindow(_container, NativeMethods.GW_CHILD);
                if (child != IntPtr.Zero)
                {
                    _child = child;
                    _findTimer.Stop();
                    ResizeChildToContainer();
                    NativeMethods.SetFocus(_child);
                }
                else if (Environment.TickCount - start > 15000)
                {
                    _findTimer.Stop();
                }
            };
            _findTimer.Start();
        }

        private IntPtr OnContainerMessage(IntPtr hwnd, uint msg, IntPtr wParam, IntPtr lParam, ref bool handled)
        {
            try
            {
                if (msg == NativeMethods.WM_SIZE) ResizeChildToContainer();
                else if (msg == NativeMethods.WM_SETFOCUS && _child != IntPtr.Zero) NativeMethods.SetFocus(_child);
                else if (msg == NativeMethods.WM_ERASEBKGND && _bgBrush != IntPtr.Zero
                         && NativeMethods.GetClientRect(_container, out var er))
                {
                    NativeMethods.FillRect(wParam, ref er, _bgBrush);
                    handled = true;
                    return new IntPtr(1);
                }
            }
            catch { /* keep Win32 message pump alive */ }
            return IntPtr.Zero;
        }

        private void ResizeChildToContainer()
        {
            if (_child == IntPtr.Zero || _container == IntPtr.Zero) return;
            if (NativeMethods.GetClientRect(_container, out var rc))
            {
                int w = Math.Max(1, rc.Right - rc.Left);
                int h = Math.Max(1, rc.Bottom - rc.Top);
                NativeMethods.MoveWindow(_child, 0, 0, w, h, true);
                _ipc?.Send("resize", new { width = w, height = h });
            }
        }

        protected override void OnRenderSizeChanged(SizeChangedInfo sizeInfo)
        {
            base.OnRenderSizeChanged(sizeInfo);
            ResizeChildToContainer();
        }

        protected override bool TranslateAcceleratorCore(ref System.Windows.Interop.MSG msg, System.Windows.Input.ModifierKeys modifiers)
        {
            if (_child == IntPtr.Zero) return false;
            try
            {
                var gti = new NativeMethods.GUITHREADINFO();
                gti.cbSize = Marshal.SizeOf(typeof(NativeMethods.GUITHREADINFO));
                if (NativeMethods.GetGUIThreadInfo(0, ref gti) && gti.hwndFocus != IntPtr.Zero)
                    return gti.hwndFocus == _child || NativeMethods.IsChild(_child, gti.hwndFocus);
            }
            catch { /* never throw out of key routing */ }
            return false;
        }

        public void Relaunch()
        {
            _child = IntPtr.Zero;
            Launch();
        }

        public void FocusChild()
        {
            try { if (_child != IntPtr.Zero) NativeMethods.SetFocus(_child); } catch { }
        }

        protected override void DestroyWindowCore(HandleRef hwnd)
        {
            if (_themeSubscribed)
            {
                VSColorTheme.ThemeChanged -= OnVsThemeChanged;
                _themeSubscribed = false;
            }
            _findTimer?.Stop();
            if (_proc != null) try { _proc.EnableRaisingEvents = false; } catch { }
            try { _ipc?.Send("shutdown"); } catch { }
            _ipc?.Dispose();
            _ipc = null;
            try { _pipeServer?.Dispose(); } catch { }
            _pipeServer = null;
            try
            {
                if (_proc != null && !_proc.HasExited)
                {
                    if (!_proc.WaitForExit(350))
                    {
                        _proc.Kill();
                        _proc.WaitForExit(250);
                    }
                }
            }
            catch { }
            _proc?.Dispose();
            _subclass?.Dispose();
            if (_container != IntPtr.Zero) NativeMethods.DestroyWindow(_container);
            if (_bgBrush != IntPtr.Zero)
            {
                NativeMethods.DeleteObject(_bgBrush);
                _bgBrush = IntPtr.Zero;
            }
            _container = IntPtr.Zero;
            _child = IntPtr.Zero;
        }
    }
}

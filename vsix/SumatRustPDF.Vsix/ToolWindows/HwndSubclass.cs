using System;

namespace SumatRustPDF.Vsix.ToolWindows
{
    internal sealed class HwndSubclass : IDisposable
    {
        public delegate IntPtr MessageHandler(IntPtr hwnd, uint msg, IntPtr wParam, IntPtr lParam, ref bool handled);

        private readonly IntPtr _hwnd;
        private readonly MessageHandler _handler;
        private readonly NativeMethods.SubclassProc _proc;
        private static readonly UIntPtr SubclassId = new UIntPtr(0x53525056); // "SRPV"
        private bool _disposed;

        public HwndSubclass(IntPtr hwnd, MessageHandler handler)
        {
            _hwnd = hwnd;
            _handler = handler;
            _proc = OnMessage;
            NativeMethods.SetWindowSubclass(_hwnd, _proc, SubclassId, UIntPtr.Zero);
        }

        private IntPtr OnMessage(IntPtr hWnd, uint uMsg, IntPtr wParam, IntPtr lParam, UIntPtr uIdSubclass, UIntPtr dwRefData)
        {
            bool handled = false;
            var result = _handler(hWnd, uMsg, wParam, lParam, ref handled);
            return handled ? result : NativeMethods.DefSubclassProc(hWnd, uMsg, wParam, lParam);
        }

        public void Dispose()
        {
            if (_disposed) return;
            _disposed = true;
            NativeMethods.RemoveWindowSubclass(_hwnd, _proc, SubclassId);
        }
    }
}

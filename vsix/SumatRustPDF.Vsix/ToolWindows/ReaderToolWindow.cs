using System;
using System.Runtime.InteropServices;
using Microsoft.VisualStudio.Imaging.Interop;
using Microsoft.VisualStudio.Shell;
using Microsoft.VisualStudio.Shell.Interop;

namespace SumatRustPDF.Vsix.ToolWindows
{
    [Guid(PackageGuids.ToolWindowGuidString)]
    public class ReaderToolWindow : ToolWindowPane
    {
        private readonly ReaderHostControl _panel;

        public ReaderToolWindow() : base(null)
        {
            Caption = "SumatRustPDF";
            BitmapImageMoniker = new ImageMoniker
            {
                Guid = PackageGuids.ImageManifest,
                Id = PackageGuids.IconReader,
            };
            _panel = new ReaderHostControl();
            _panel.TitleChanged += OnDocumentTitleChanged;
            _panel.ActivateFrameRequested += OnActivateFrameRequested;
            Content = _panel;
        }

        private void OnDocumentTitleChanged(string docTitle)
        {
            var trimmed = (docTitle ?? "").Trim();
            Caption = string.IsNullOrEmpty(trimmed) || string.Equals(trimmed, "SumatRustPDF", StringComparison.OrdinalIgnoreCase)
                ? "SumatRustPDF"
                : "SumatRustPDF  -  " + trimmed;
        }

        private void OnActivateFrameRequested()
        {
            ThreadHelper.ThrowIfNotOnUIThread();
            if (Frame is IVsWindowFrame f)
            {
                try { f.Show(); } catch { }
            }
        }
    }
}

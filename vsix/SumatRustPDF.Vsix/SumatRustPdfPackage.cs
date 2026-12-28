using System;
using System.Runtime.InteropServices;
using System.Threading;
using Microsoft.VisualStudio.Shell;
using SumatRustPDF.Vsix.ToolWindows;
using Task = System.Threading.Tasks.Task;

namespace SumatRustPDF.Vsix
{
    [PackageRegistration(UseManagedResourcesOnly = true, AllowsBackgroundLoading = true)]
    [InstalledProductRegistration("SumatRustPDF", "SumatRustPDF (Rust + GPUI + MuPDF) as a dockable VS tool window.", "0.5.0")]
    [ProvideMenuResource("Menus.ctmenu", 1)]
    [ProvideToolWindow(typeof(ReaderToolWindow))]
    [Guid(PackageGuids.PackageGuidString)]
    public sealed class SumatRustPdfPackage : AsyncPackage
    {
        protected override async Task InitializeAsync(CancellationToken cancellationToken, IProgress<ServiceProgressData> progress)
        {
            await base.InitializeAsync(cancellationToken, progress);
            await Commands.ShowReaderCommand.InitializeAsync(this);
        }
    }
}

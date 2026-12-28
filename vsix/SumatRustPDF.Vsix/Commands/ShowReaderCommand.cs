using System;
using System.ComponentModel.Design;
using Microsoft.VisualStudio.Shell;
using SumatRustPDF.Vsix.ToolWindows;
using Task = System.Threading.Tasks.Task;

namespace SumatRustPDF.Vsix.Commands
{
    internal sealed class ShowReaderCommand
    {
        private readonly AsyncPackage _package;

        private ShowReaderCommand(AsyncPackage package, OleMenuCommandService commandService)
        {
            _package = package;
            var cmdId = new CommandID(PackageGuids.CmdSet, PackageGuids.CmdIdShowReader);
            commandService.AddCommand(new MenuCommand(Execute, cmdId));
        }

        public static async Task InitializeAsync(AsyncPackage package)
        {
            await ThreadHelper.JoinableTaskFactory.SwitchToMainThreadAsync(package.DisposalToken);
            var commandService = (OleMenuCommandService)await package.GetServiceAsync(typeof(IMenuCommandService));
            if (commandService != null)
            {
                _ = new ShowReaderCommand(package, commandService);
            }
        }

        private void Execute(object sender, EventArgs e)
        {
            _package.JoinableTaskFactory.RunAsync(async () =>
            {
                var window = await _package.ShowToolWindowAsync(
                    typeof(ReaderToolWindow), 0, true, _package.DisposalToken);
                if (window?.Frame == null)
                    throw new NotSupportedException("Cannot create SumatRustPDF tool window.");
            }).FileAndForget("SumatRustPDF.Vsix/ShowReader");
        }
    }
}

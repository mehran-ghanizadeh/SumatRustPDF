using System;

namespace SumatRustPDF.Vsix
{
    internal static class PackageGuids
    {
        public const string PackageGuidString = "6a19c5d1-dfcc-4fcb-9e35-001ebe509d5d";
        public const string CmdSetGuidString = "46c437d1-ba73-4567-a270-d51c70920089";
        public const string ToolWindowGuidString = "c538046b-ee3c-44cd-9858-be33a0338456";

        public static readonly Guid CmdSet = new Guid(CmdSetGuidString);

        public const int CmdIdShowReader = 0x0100;

        // Custom image moniker (must match sumatrustpdf.imagemanifest).
        public const string ImageManifestGuidString = "9b840c00-e184-49be-9914-8affb7c23fd2";
        public static readonly Guid ImageManifest = new Guid(ImageManifestGuidString);
        public const int IconReader = 1;
    }
}

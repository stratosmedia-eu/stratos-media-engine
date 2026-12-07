// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

namespace StratosMedia.Engine.Tests.TestData;

/// <summary>The tiny committed media fixtures of the Rust core (<c>crates/sme-media/tests/fixtures/</c>).</summary>
internal static class Fixtures
{
    private static readonly string Root = Locate();

    /// <summary>Reads a fixture whole.</summary>
    /// <param name="relativePath">Path below the fixtures folder, with <c>/</c> separators (<c>h264_aac.mp4</c>).</param>
    /// <returns>The bytes.</returns>
    public static byte[] Read(string relativePath) =>
        File.ReadAllBytes(Path.Combine(Root, relativePath.Replace('/', Path.DirectorySeparatorChar)));

    private static string Locate()
    {
        var directory = new DirectoryInfo(AppContext.BaseDirectory);
        while (directory is not null && !File.Exists(Path.Combine(directory.FullName, "StratosMedia.Engine.slnx")))
        {
            directory = directory.Parent;
        }

        return directory is null
            ? throw new DirectoryNotFoundException("The repository root (StratosMedia.Engine.slnx) was not found.")
            : Path.Combine(directory.FullName, "crates", "sme-media", "tests", "fixtures");
    }
}

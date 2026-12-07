// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

namespace StratosMedia.Engine.Tests;

/// <summary>Proves the chain C# → LibraryImport → C ABI → Rust on the machine that runs the tests.</summary>
public sealed class EngineInfoTests
{
    [Fact]
    public void NativeAbiVersion_LoadedLibrary_MatchesAssembly()
    {
        EngineInfo.NativeAbiVersion.Should().Be(6u);
        EngineInfo.IsNativeCompatible.Should().BeTrue();
    }

    [Fact]
    public void Hello_Name_ReturnsGreetingFromRust()
    {
        var greeting = EngineInfo.Hello("Stratos");

        greeting.Should().StartWith("Hello, Stratos, from Stratos Media Engine ");
    }

    [Fact]
    public void Hello_EmptyName_GreetsWorld()
    {
        EngineInfo.Hello(string.Empty).Should().StartWith("Hello, world, from ");
    }

    [Fact]
    public void Hello_NonAsciiName_RoundTripsUtf8()
    {
        EngineInfo.Hello("Škvorc 🎬").Should().StartWith("Hello, Škvorc 🎬, from ");
    }

    [Fact]
    public void Hello_GreetingLargerThanStackBuffer_UsesRentedBuffer()
    {
        var name = new string('x', 1000);

        var greeting = EngineInfo.Hello(name);

        greeting.Should().Contain(name).And.StartWith("Hello, x");
    }

    [Fact]
    public void Hello_Null_Throws()
    {
        var act = () => EngineInfo.Hello(null!);

        act.Should().Throw<ArgumentNullException>();
    }
}

// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

namespace StratosMedia.Engine.Probing;

/// <summary>A fraction such as a time base (<c>1/10240</c>) or a frame rate, exactly as the engine reports it.</summary>
/// <param name="Numerator">The numerator.</param>
/// <param name="Denominator">The denominator (greater than zero in a probe result).</param>
public readonly record struct Rational(ulong Numerator, ulong Denominator)
{
    /// <summary>ffprobe's text form, <c>num/den</c>.</summary>
    /// <returns>The fraction as text.</returns>
    public override string ToString() => $"{Numerator}/{Denominator}";
}

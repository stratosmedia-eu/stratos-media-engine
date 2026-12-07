// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

namespace StratosMedia.Engine.Probing;

/// <summary>An exact time or duration: <see cref="Ticks"/> units of <see cref="TimeBase"/> seconds.</summary>
/// <param name="Ticks">Count of time-base units.</param>
/// <param name="TimeBase">Seconds per tick.</param>
public readonly record struct MediaTime(ulong Ticks, Rational TimeBase);

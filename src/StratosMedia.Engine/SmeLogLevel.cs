// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

namespace StratosMedia.Engine;

/// <summary>Levels of the engine's log messages (<c>SME_LOG_*</c> in <c>sme.h</c>), most important first.</summary>
public enum SmeLogLevel
{
    /// <summary>An operation failed.</summary>
    Error = 1,

    /// <summary>Something unexpected that the engine handled.</summary>
    Warning = 2,

    /// <summary>Start and end of larger operations.</summary>
    Info = 3,

    /// <summary>Details for developers.</summary>
    Debug = 4,

    /// <summary>Very detailed, per packet or per call.</summary>
    Trace = 5,
}

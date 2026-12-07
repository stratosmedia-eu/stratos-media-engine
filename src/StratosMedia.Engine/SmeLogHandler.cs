// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

namespace StratosMedia.Engine;

/// <summary>
/// Receives one engine log message. May run on any thread; exceptions it throws are caught (see
/// <c>SmeLog</c>). It must not call into the engine (create a context, set the handler): the native side holds a lock
/// while it runs.
/// </summary>
/// <param name="level">The message's level.</param>
/// <param name="message">The engine's own text (never media file content).</param>
public delegate void SmeLogHandler(SmeLogLevel level, string message);

<?php

// The declarations of the `ocean` extension (ADR-0021), for the analyzer.
// sea reads this copy, built into it, for every application; the package
// ships it too, for other tools, and Composer does not autoload it. The
// extension registers the same functions and classes:
// crates/ocean-ext/phpt/ext/002-stubs.phpt compares the two, so neither
// changes alone. Types beyond PHP's own (generics, shapes) are written
// in the docblocks.
//
// Internal: applications use the framework's classes, which wrap these,
// and these may change in any release.

declare(strict_types=1);

namespace Ocean\Ext;

/**
 * The extension's version: the version of Ocean it was built with, which
 * must be the letshark/ocean package's.
 *
 * @return non-empty-string
 */
function version(): string {}

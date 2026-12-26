<?php

declare(strict_types=1);

namespace Ocean\Worker;

/**
 * A worker needs the `ocean` extension at exactly the version of the
 * letshark/ocean package it runs (ADR-0021). A stale extension would fail
 * in a call, long after the worker reported ready; the worker script
 * checks it at start instead, and stops with this message.
 */
final class Extension
{
    /** The extension's name, as phpversion() and extension_loaded() take it. */
    public const string NAME = 'ocean';

    /**
     * Why a worker of letshark/ocean $expected cannot start with the
     * extension version $loaded (phpversion('ocean'): false when it is not
     * loaded), or null when it can.
     */
    public static function problem(string|false $loaded, string $expected): ?string
    {
        if ($loaded === false) {
            return \sprintf(
                'the %1$s extension is not loaded, and letshark/ocean %2$s needs it at version %2$s;'
                . ' load it with extension=%1$s (Ocean\'s images do)',
                self::NAME,
                $expected,
            );
        }
        if ($loaded !== $expected) {
            return \sprintf(
                'the %1$s extension %2$s is loaded, and this is letshark/ocean %3$s:'
                . ' they must be the same version; install the %1$s extension %3$s',
                self::NAME,
                $loaded,
                $expected,
            );
        }

        return null;
    }
}

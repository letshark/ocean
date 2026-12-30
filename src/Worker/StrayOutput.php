<?php

declare(strict_types=1);

namespace Ocean\Worker;

/**
 * A worker's stdout carries frames only (ADR-0015). Anything else written
 * there, an `echo` in the application or an error PHP displays, would
 * corrupt the next frame and cost the worker its connection to the
 * runtime.
 */
final class StrayOutput
{
    /**
     * Sends everything the application prints, and every error PHP
     * displays, to stderr, where the runtime passes it on to its log. Call
     * once at boot, before Loop::run(). Frames go to descriptor 1 through
     * the ocean extension's channel, which bypasses PHP's output.
     */
    public static function toStderr(): void
    {
        ini_set('display_errors', 'stderr');
        ob_start(
            static function (string $buffer): string {
                if ($buffer !== '') {
                    fwrite(\STDERR, $buffer);
                }

                return '';
            },
            1,
        );
    }
}

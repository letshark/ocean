<?php

declare(strict_types=1);

// A worker for crates/ocean-runtime/tests/dispatch.rs that cannot boot: it
// says why on stderr and exits before its ready frame.

fwrite(\STDERR, "boot-fails: the application cannot start\n");
exit(3);

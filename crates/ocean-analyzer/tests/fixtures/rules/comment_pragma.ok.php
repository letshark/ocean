<?php

declare(strict_types=1);

namespace Fixture\CommentPragma;

/**
 * The pragma's words where Mago would not read a pragma are not one: in the
 * middle of a comment line (see @mago-ignore), or in a string.
 */
function mentions(): string
{
    // A note on the @mago-ignore pragma, which Ocean does not read.
    /* Neither does it read
       a later @mago-expect line that starts with other words. */
    return '// @mago-ignore analysis:non-existent-function';
}

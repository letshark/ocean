<?php

declare(strict_types=1);

namespace Fixture\CommentPragmaBad;

/**
 * Every form of Mago's comment pragmas: each is reported as an error, and
 * what it names is reported as if it were not there.
 */
function lineComment(): void
{
    // @mago-ignore analysis:non-existent-function // expect: comment-pragma
    undefined_one(); // expect: non-existent-function
}

function hashComment(): void
{
    # @mago-expect analysis:non-existent-function // expect: comment-pragma, no-hash-comment
    undefined_two(); // expect: non-existent-function
}

function blockComment(): void
{
    /* @mago-ignore analysis:non-existent-function */ // expect: comment-pragma
    undefined_three(); // expect: non-existent-function
}

/**
 * A pragma in a docblock, with a count.
 *
 * @mago-expect analysis:non-existent-function(2) // expect: comment-pragma
 */
function docblock(): void
{
    undefined_four(); // expect: non-existent-function
    undefined_five(); // expect: non-existent-function
}

function everything(): void
{
    /* @mago-ignore all */ // expect: comment-pragma
    undefined_six(); // expect: non-existent-function
}

function lint(): void
{
    // @mago-ignore lint:no-redundant-parentheses // expect: comment-pragma
    (undefined_seven()); // expect: non-existent-function, no-redundant-parentheses
}

function sameLine(): void
{
    undefined_eight(); // @mago-ignore analysis:non-existent-function // expect: non-existent-function, comment-pragma
}

<?php

declare(strict_types=1);

namespace Fixture\UriBad;

use Uri\Rfc3986\Uri;

function host(Uri $uri): string
{
    return $uri->host(); // expect: non-existent-method, mixed-return-statement
}

function parseNumber(): ?Uri
{
    return Uri::parse(42); // expect: invalid-argument
}

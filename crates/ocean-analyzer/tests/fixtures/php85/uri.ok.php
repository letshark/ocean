<?php

declare(strict_types=1);

namespace Fixture\Uri;

use Uri\Rfc3986\Uri;
use Uri\WhatWg\Url;

function host(string $address): string
{
    return Uri::parse($address)?->getHost() ?? '';
}

function asciiHost(string $address): string
{
    return new Url($address)->getAsciiHost() ?? '';
}

echo host('https://example.com/a?b=c'), ' ', asciiHost('https://bücher.example/'), "\n";

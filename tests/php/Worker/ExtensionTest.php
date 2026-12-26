<?php

declare(strict_types=1);

namespace Ocean\Tests\Worker;

use Ocean\Worker\Extension;
use PHPUnit\Framework\Attributes\CoversClass;
use PHPUnit\Framework\TestCase;

#[CoversClass(Extension::class)]
final class ExtensionTest extends TestCase
{
    public function testTheSameVersionStarts(): void
    {
        self::assertNull(Extension::problem('0.2.0', '0.2.0'));
        self::assertNull(Extension::problem('0.2.0-beta.1', '0.2.0-beta.1'));
    }

    public function testAMissingExtensionIsNamedWithTheVersionItMustHave(): void
    {
        self::assertSame(
            'the ocean extension is not loaded, and letshark/ocean 0.2.0 needs it at version 0.2.0;'
            . " load it with extension=ocean (Ocean's images do)",
            Extension::problem(false, '0.2.0'),
        );
    }

    public function testAnotherVersionNamesBoth(): void
    {
        self::assertSame(
            'the ocean extension 0.1.9 is loaded, and this is letshark/ocean 0.2.0:'
            . ' they must be the same version; install the ocean extension 0.2.0',
            Extension::problem('0.1.9', '0.2.0'),
        );
    }

    public function testOnlyTheExactVersionPasses(): void
    {
        foreach (['v0.2.0', '0.2', '0.2.0.0', '0.2.0-beta.1', '0.2.0 ', ''] as $loaded) {
            self::assertNotNull(Extension::problem($loaded, '0.2.0'), var_export($loaded, true));
        }
    }
}

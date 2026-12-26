<?php

declare(strict_types=1);

// Prints, as JSON, the surface (surface.inc) the stubs file named by the
// first argument declares. Run by ext/002-stubs.phpt with `php -n`: no
// extension is loaded, so the stubs cannot clash with it.

require __DIR__ . '/surface.inc';

$functionsBefore = get_defined_functions()['user'];
$classesBefore = [...get_declared_classes(), ...get_declared_interfaces(), ...get_declared_traits()];

require $argv[1];

$functions = array_map(
    static fn (string $name): ReflectionFunction => new ReflectionFunction($name),
    array_values(array_diff(get_defined_functions()['user'], $functionsBefore)),
);
$classes = array_map(
    static fn (string $name): ReflectionClass => new ReflectionClass($name),
    array_values(array_diff(
        [...get_declared_classes(), ...get_declared_interfaces(), ...get_declared_traits()],
        $classesBefore,
    )),
);

echo json_encode(ocean_surface($functions, $classes), JSON_THROW_ON_ERROR | JSON_UNESCAPED_SLASHES);

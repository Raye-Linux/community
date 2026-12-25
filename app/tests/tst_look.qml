import QtQuick
import QtTest
import "../look.js" as Look

TestCase {
    name: "Look"

    function test_the_accent_reaches_the_page() {
        const js = Look.script({ accent: "#2a78c8", light: "#ff3d85cc", text: "#1f5f9f", soft: "#1d2d42", on: "#ffffff" });
        verify(js.includes("s.setProperty('--raye-accent-on','#ffffff');"));
        verify(js.includes("s.setProperty('--raye-accent','#2a78c8');"));
        verify(js.includes("s.setProperty('--raye-accent-light','#"));
        verify(!js.includes("removeProperty"));
    }

    // the text colour of a desktop by day is dark, the page never is light
    function test_links_read_on_the_dark_page() {
        for (const color of ["#1f5f9f", "#7a5b00", "#5a1fd0", "#8c1d18", "#000000", "#ffd54a"]) {
            const js = Look.script({ accent: color, light: color, text: color, soft: color, on: color });
            const shown = /'--raye-accent-text','(#[0-9a-f]{6})'/.exec(js)[1];
            const contrast = (Look.luminance(shown) + 0.05) / (Look.luminance(Look.SURFACE) + 0.05);
            verify(contrast >= Look.READABLE, color + " became " + shown + ", " + contrast);
        }
        // a light accent stays as it is, a dark one keeps its hue
        verify(Look.script({ accent: "#ffd54a" }).includes("'--raye-accent-text','#ffd54a'"));
        compare(Look.onDark("#0000c0").slice(1, 3), Look.onDark("#0000c0").slice(3, 5));
    }

    function test_the_default_violet_sets_nothing() {
        const js = Look.script(null);
        verify(!js.includes("setProperty"));
        compare(js.split("removeProperty").length - 1, 5);
    }

    function test_only_a_plain_colour_goes_in() {
        const js = Look.script({ accent: "red');alert(1);('", light: "", text: undefined, soft: "#12345" });
        verify(!js.includes("alert"));
        verify(!js.includes("setProperty"));
    }
}

import QtQuick
import QtTest
import "../look.js" as Look

TestCase {
    name: "Look"

    function test_the_accent_reaches_the_page() {
        const js = Look.script({ accent: "#2a78c8", light: "#ff3d85cc", text: "#1f5f9f", soft: "#1d2d42", on: "#ffffff" });
        verify(js.includes("s.setProperty('--raye-accent-on','#ffffff');"));
        verify(js.includes("s.setProperty('--raye-accent','#2a78c8');"));
        verify(js.includes("s.setProperty('--raye-accent-light','#3d85cc');"));
        verify(!js.includes("removeProperty"));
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

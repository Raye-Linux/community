cmake_minimum_required(VERSION 3.16)
project(raye-community-window LANGUAGES CXX)

find_package(Qt6 6.8 REQUIRED COMPONENTS DBus Qml Widgets WebEngineQuick)
set(CMAKE_AUTOMOC ON)
add_executable(raye-community-window main.cpp)
target_compile_features(raye-community-window PRIVATE cxx_std_17)
target_link_libraries(raye-community-window PRIVATE
    Qt6::DBus Qt6::Qml Qt6::Widgets Qt6::WebEngineQuick)
install(TARGETS raye-community-window RUNTIME DESTINATION bin)

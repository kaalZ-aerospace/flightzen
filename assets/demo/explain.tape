# README GIF: 10-second `flightzen explain` clip.
# Render from the repo root:  cargo build -p flightzen && vhs assets/demo/explain.tape
Output assets/demo/flightzen-explain.gif
Set Shell "bash"
Set FontSize 18
Set Width 1360
Set Height 640
Set Padding 24
Set Theme "Dracula"
Set TypingSpeed 35ms
Hide
Type "export PATH=$PWD/target/debug:$PATH PS1='$ ' && clear"
Enter
Sleep 1s
Show
Type "flightzen explain --dict fixtures/kz-sim-1.flightzen 18c8c00000042f11010001"
Sleep 400ms
Enter
Sleep 6s

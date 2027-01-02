(* What every device of the line does in the same way: start, watch that it really runs, stop,
   watch that it really stops, and give an alarm. A new kind of device only says how the program
   sees that it runs, and that is all that a belt or a drive has below. *)
TYPE
    DeviceState : (Stopped, Starting, Running, Faulted);
END_TYPE

// What the main loop needs from every device in the line, regardless of its kind.
INTERFACE Device
    METHOD Start
    END_METHOD

    METHOD Stop
    END_METHOD

    METHOD Run
    VAR_INPUT
        Reset : BOOL; // on for one scan
    END_VAR
    END_METHOD

    PROPERTY State : DeviceState
    GET
    END_GET
    END_PROPERTY
END_INTERFACE

// A device with a speed controller, reached from a Device reference with ?=.
INTERFACE SpeedDevice EXTENDS Device
    PROPERTY AtSpeed : BOOL
    GET
    END_GET
    END_PROPERTY
END_INTERFACE

// ABSTRACT: there is no device that is only this. It needs IsRunning from a block that extends it.
FUNCTION_BLOCK ABSTRACT BaseDevice IMPLEMENTS Device
VAR_INPUT
    StartTime : TIME := T#3s; // so long it may take to start
    StopTime : TIME := T#2s; // and to stop
END_VAR
VAR_OUTPUT
    On : BOOL; // to the contactor or drive
END_VAR
VAR
    Now : DeviceState;
    LateTimer : TON;
    StillTimer : TON;
    DidNotRun, DidNotStop : BOOL; // why it is faulted
    NotRunning : ALARM := (Text := 'The device stopped by itself, or did not start in time');
    StillRunning : ALARM := (Text := 'The device still runs although it is off: check its contactor');
END_VAR
VAR RETAIN // also after a restart of the PLC
    Starts : UDINT; // for maintenance
END_VAR

METHOD Start
    IF Now = DeviceState#Stopped THEN
        Now := DeviceState#Starting;
        Starts := Starts + 1;
    END_IF;
END_METHOD

// Without words about a fault: that stays until the reset.
METHOD Stop
    IF Now <> DeviceState#Faulted THEN
        Now := DeviceState#Stopped;
    END_IF;
END_METHOD

// Once in each scan, after Start or Stop.
METHOD Run
VAR_INPUT
    Reset : BOOL; // on for one scan
END_VAR
    LateTimer(IN := Now = DeviceState#Starting AND NOT IsRunning(), PT := StartTime);
    StillTimer(IN := Now = DeviceState#Stopped AND IsRunning(), PT := StopTime);
    CASE Now OF
        DeviceState#Stopped:
            DidNotStop := StillTimer.Q;
        DeviceState#Starting:
            IF IsRunning() THEN
                Now := DeviceState#Running;
            ELSE
                DidNotRun := LateTimer.Q;
            END_IF;
        DeviceState#Running:
            DidNotRun := NOT IsRunning();
        DeviceState#Faulted:
            // No reset while it runs although it is off.
            IF Reset AND NOT IsRunning() THEN
                DidNotRun := FALSE;
                DidNotStop := FALSE;
                Now := DeviceState#Stopped;
            END_IF;
    END_CASE;
    IF DidNotRun OR DidNotStop THEN
        Now := DeviceState#Faulted;
    END_IF;
    On := Now = DeviceState#Starting OR Now = DeviceState#Running;

    // The reset button also acknowledges. The path of an alarm tells which device it is.
    NotRunning(Signal := DidNotRun, Ack := Reset);
    StillRunning(Signal := DidNotStop, Ack := Reset);
END_METHOD

// PROTECTED: only for this block and those that extend it.
METHOD PROTECTED ABSTRACT IsRunning : BOOL
END_METHOD

PROPERTY State : DeviceState
GET
    State := Now;
END_GET
END_PROPERTY
END_FUNCTION_BLOCK

// A motor on a contactor.
FUNCTION_BLOCK Belt EXTENDS BaseDevice
VAR_INPUT
    Contact : BOOL; // of the contactor, on while it is closed
END_VAR

METHOD PROTECTED OVERRIDE IsRunning : BOOL
    IsRunning := Contact;
END_METHOD
END_FUNCTION_BLOCK

// A motor on a drive with a speed.
FUNCTION_BLOCK Drive EXTENDS BaseDevice IMPLEMENTS SpeedDevice
VAR_INPUT
    Speed : REAL; // measured, in %
    Wanted : REAL := 50.0; // in %
END_VAR
VAR_OUTPUT
    Setpoint : REAL; // to the drive, in %
END_VAR

// Going: near its speed when it is on, and turning at all when it is off.
METHOD PROTECTED OVERRIDE IsRunning : BOOL
    IF On THEN
        IsRunning := Speed > 0.9 * Wanted;
    ELSE
        IsRunning := Speed > 2.0;
    END_IF;
END_METHOD

// The same as every device, and then the speed.
METHOD OVERRIDE Run
VAR_INPUT
    Reset : BOOL;
END_VAR
    SUPER.Run(Reset := Reset);
    Setpoint := SEL(On, 0.0, Wanted);
END_METHOD

PROPERTY AtSpeed : BOOL
GET
    AtSpeed := State = DeviceState#Running AND Speed > 0.9 * Wanted;
END_GET
END_PROPERTY
END_FUNCTION_BLOCK

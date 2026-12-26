import Base

type Switch is Data:
  Off{}
  On{}

def allow(grant: Switch, cancelled: Switch, room: Switch) -> Switch:
  match grant:
    case Off{}:
      Off{}
    case On{}:
      match cancelled:
        case On{}:
          Off{}
        case Off{}:
          room

law denied:
  for cancelled: Switch
  for room: Switch
  {allow(Off{}, cancelled, room) == Off{} : Switch}

def denied(cancelled, room):
  {==}

law stopped:
  for grant: Switch
  for room: Switch
  {allow(grant, On{}, room) == Off{} : Switch}

def stopped(grant, room):
  match grant:
    case Off{}:
      {==}
    case On{}:
      {==}

law eligible:
  for room: Switch
  {allow(On{}, Off{}, room) == room : Switch}

def eligible(room):
  {==}

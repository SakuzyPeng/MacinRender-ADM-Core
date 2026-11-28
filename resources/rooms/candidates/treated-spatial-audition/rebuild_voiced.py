"""Apply the fitted late calibration to the measured spatial residual over a reference wet field."""
import argparse
import hashlib
import json
import math
from pathlib import Path
import numpy as np
import torch
from direction_mix import mix_directions

def asset(room):
    m=json.loads(room.read_bytes());e=m['assets']['late'];b=(room.parent/e['file']).read_bytes()
    if hashlib.sha256(b).hexdigest()!=e['sha256']:raise ValueError("Late FIR digest mismatch")
    h=np.frombuffer(b,e['dtype']).reshape(e['shape']).astype('float64')
    return m,h*np.sqrt(m['late_energy']/h.shape[-2])

def basis(x,knots,log=False):
    if log:x,knots=np.log2(np.maximum(x,20.)),np.log2(np.maximum(knots,20.))
    j=np.clip(np.searchsorted(knots,x,side='right')-1,0,len(knots)-2);w=np.clip((x-knots[j])/(knots[j+1]-knots[j]),0,1)
    a=np.zeros((len(x),len(knots)));a[np.arange(len(x)),j]=1-w;a[np.arange(len(x)),j+1]=w
    return torch.tensor(a,dtype=torch.float32).double()

def build(ray_room,neutral_room,settings):
    torch.set_num_threads(2)
    m,source=asset(ray_room);n,ref=asset(neutral_room);rate=m['sample_rate']
    if rate!=n['sample_rate'] or source.shape[1]!=ref.shape[0]:raise ValueError("Room rate or direction count differs")
    if m['assets']['late_directions']['sha256']!=n['assets']['late_directions']['sha256']:raise ValueError("Direction basis differs")
    result=source-source.mean(axis=0,keepdims=True)
    win=4096*rate//48000;hop=512*rate//48000;window=torch.hann_window(win,dtype=torch.float64)
    st=torch.stft(torch.from_numpy(ref),win,hop_length=hop,window=window,return_complex=True,pad_mode='constant')
    f=np.fft.rfftfreq(win,1/rate)
    fw=basis(f,np.array(settings['frequency_hz']),True);tw=basis(np.arange(st.shape[-1])*hop/rate,np.array(settings['time_s'])).T
    rot=np.zeros_like(f);rot[1:-1]=np.exp(-.5*(np.log2(f[1:-1]/50)/.5)**2)
    origin=round(n['late_predelay_seconds']*rate)
    body=ref.shape[1]
    for i in range(len(source)):
        controls=np.asarray(settings['control_db'])+np.array(settings['anchor_db'][i])[:,None]
        db=fw@torch.tensor(controls,dtype=torch.float64)@tw
        phase=math.pi/180*(settings['low_carrier_phase_deg']+settings['anchor_phase'][i])*torch.from_numpy(rot)
        response=torch.istft(st*(db*(math.log(10)/20)+1j*phase[:,None]).exp(),win,hop_length=hop,window=window,length=body)
        result[i,:,origin:origin+body]+=response.numpy()
    energy=float(np.mean(np.sum(result*result,axis=(1,2))))
    unbalanced = (result/np.sqrt(energy/source.shape[1])).astype('<f4')
    return mix_directions(unbalanced, settings['direction_balance'], rate, m['assets']['late_directions']['sha256']), energy

if __name__=='__main__':
    p=argparse.ArgumentParser(description=__doc__)
    for name in ('ray-room','neutral-room','settings','output'):p.add_argument('--'+name,type=Path,required=True)
    a=p.parse_args();h,energy=build(a.ray_room,a.neutral_room,json.loads(a.settings.read_bytes()))
    b=h.tobytes()
    with a.output.open('xb') as f:f.write(b)
    print(json.dumps(dict(late_energy=energy,sha256=hashlib.sha256(b).hexdigest())))
